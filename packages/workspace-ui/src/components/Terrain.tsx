/**
 * Phase 5 UI: elevation sources (spacing, units, datum, bounds, documentation), line profiles at
 * an explicit interval with gaps, and the 3D scene (terrain, exaggeration, buildings with
 * mapped, estimated or unknown heights).
 */
import { useEffect, useState } from "react";
import { ONLINE_TERRAIN_ID, onlineAllowed, onlineProfile } from "../online";
import { GuideLink } from "./Guides";
import { addElevationForView, elevationTooBig } from "./OsmData";
import { type ElevationSource, type Profile, errorText } from "../data";
import type { LngLat } from "../geo";
import { type Workspace, useWs } from "../store";
import { BUILDINGS_3D_MINZOOM } from "../style";

function PanelHead({ ws, title }: { ws: Workspace; title: string }) {
  return (
    <header className="panel-head">
      <h2>{title}</h2>
      <button data-tip="Close" type="button" className="icon-btn panel-close" aria-label="Close panel" onClick={() => ws.setState({ panel: null })}>
        ×
      </button>
    </header>
  );
}

const UNIT: Record<string, string> = { m: "metres", ft: "feet", usFt: "US survey feet" };

/** Distance–elevation chart; NoData samples break the line and are marked. */
export function ProfileChart({ p }: { p: Profile }) {
  const W = 320;
  const H = 150;
  const pad = 30;
  const vals = p.samples.map((s) => s.elevationM).filter((v): v is number => v !== null);
  const lo = vals.length ? Math.min(...vals) : 0;
  const hi = vals.length ? Math.max(...vals) : 1;
  const x = (d: number) => pad + (d / Math.max(1e-9, p.lengthM)) * (W - 2 * pad);
  const y = (v: number) => H - pad - ((v - lo) / Math.max(1e-9, hi - lo)) * (H - 2 * pad);
  const segs: string[] = [];
  let cur = "";
  for (const s of p.samples) {
    if (s.elevationM === null) {
      if (cur) segs.push(cur);
      cur = "";
      continue;
    }
    cur += `${cur ? "L" : "M"}${x(s.distanceM).toFixed(1)},${y(s.elevationM).toFixed(1)}`;
  }
  if (cur) segs.push(cur);
  return (
    <figure className="series-chart">
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`Elevation profile, ${p.samples.length} samples, ${p.gaps} gaps`} data-testid="profile-chart" data-samples={p.samples.length} data-gaps={p.gaps}>
        <line x1={pad} y1={H - pad} x2={W - pad} y2={H - pad} stroke="currentColor" opacity={0.3} />
        <text x={2} y={pad} fontSize={9}>{hi.toFixed(1)} m</text>
        <text x={2} y={H - pad} fontSize={9}>{lo.toFixed(1)} m</text>
        {segs.map((d, i) => (
          <path key={i} d={d} fill="none" stroke="#1f6feb" strokeWidth={1.5} />
        ))}
        {p.samples.map((s, i) =>
          s.elevationM === null ? <line key={i} x1={x(s.distanceM)} x2={x(s.distanceM)} y1={pad} y2={H - pad} stroke="#d1242f" strokeDasharray="2 2" opacity={0.5} /> : null,
        )}
        <text x={pad} y={H - 10} fontSize={9}>0 m</text>
        <text x={W - pad} y={H - 10} fontSize={9} textAnchor="end">{p.lengthM.toFixed(0)} m</text>
      </svg>
      <figcaption className="muted">
        Every {p.intervalM} m along the ellipsoid, {p.interpolation}; elevations in metres{p.verticalDatum ? ` (${p.verticalDatum})` : ""}
        {p.gaps ? ` · ${p.gaps} sample(s) without data shown as dashed lines` : ""}
      </figcaption>
    </figure>
  );
}

export function TerrainPanel({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const datasets = useWs(ws, (s) => s.datasets);
  const view3d = useWs(ws, (s) => s.view3d);
  const eo = transport.data?.eo;
  const [sources, setSources] = useState<ElevationSource[]>([]);
  const [line, setLine] = useState<LngLat[]>([]);
  const [drawing, setDrawing] = useState(false);
  const [interval, setInterval] = useState("30");
  const [interp, setInterp] = useState<"bilinear" | "nearest">("bilinear");
  const [source, setSource] = useState("");
  const [profile, setProfile] = useState<Profile | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [demBusy, setDemBusy] = useState(false);
  const [demMsg, setDemMsg] = useState<string | null>(null);
  const terrainReadOnly = useWs(ws, (s) => s.readOnly);
  useWs(ws, (s) => s.doc.views[0]); // re-check the view size when the map moves
  const pid = projectId === "public" ? "" : projectId;
  const network = useWs(ws, (s) => s.network);
  const online = onlineAllowed({ network, transport });
  // The online Terrain Tiles cover the world; listed after the elevation models on this device.
  const choices = [...sources.map((s) => ({ id: s.id, title: s.title })), ...(online ? [{ id: ONLINE_TERRAIN_ID, title: "Online: Terrain Tiles (world, about 30 m)" }] : [])];

  useEffect(() => {
    if (!eo?.terrainSources) return;
    void eo
      .terrainSources(pid)
      .then((s) => {
        setSources(s);
        setSource((cur) => cur || s[0]?.id || (online ? ONLINE_TERRAIN_ID : ""));
      })
      .catch((e) => setMsg(errorText(e)));
  }, [eo, pid, datasets, online]);

  // Drawing: every map click adds a vertex until "Finish".
  useEffect(() => {
    if (!drawing) return;
    const arm = () =>
      ws.setState({
        pick: (p) => {
          setLine((l) => [...l, p]);
          arm();
        },
      });
    arm();
    return () => ws.setState({ pick: null });
  }, [drawing, ws]);

  if (!eo?.terrainSources) return null;
  const run = async () => {
    setMsg(null);
    try {
      if (line.length < 2) throw new Error("click at least two points on the map");
      // A line outside the chosen elevation model uses the online Terrain Tiles (when connected).
      const src = sources.find((s) => s.id === source);
      const outside = src ? line.some(([x, y]) => x < src.bounds[0] || x > src.bounds[2] || y < src.bounds[1] || y > src.bounds[3]) : false;
      const useOnline = source === ONLINE_TERRAIN_ID || (outside && online);
      if (useOnline && source !== ONLINE_TERRAIN_ID) {
        setSource(ONLINE_TERRAIN_ID);
        setMsg(`The line is outside ${src?.title ?? "the elevation model"}, so the online Terrain Tiles were used.`);
      }
      const p = useOnline ? await onlineProfile(line, Number(interval)) : await eo.profile?.(pid, { line, intervalM: Number(interval), interpolation: interp, source });
      if (p) setProfile(p);
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const set3d = (v: Partial<typeof view3d>) => ws.setState({ view3d: { ...ws.getState().view3d, source: ws.getState().view3d.source ?? source ?? null, ...v } });
  /** The elevation source for 3D: the online tiles when the view is outside every installed model. */
  const source3d = () => {
    const b = ws.getState().mapApi?.bounds();
    const c: [number, number] | null = b ? [(b[0] + b[2]) / 2, (b[1] + b[3]) / 2] : null;
    const covering = c ? sources.find((s) => c[0] >= s.bounds[0] && c[0] <= s.bounds[2] && c[1] >= s.bounds[1] && c[1] <= s.bounds[3]) : sources[0];
    return covering?.id ?? (online ? ONLINE_TERRAIN_ID : (source || choices[0]?.id || null));
  };

  return (
    <section className="panel terrain-panel" aria-label="Terrain" data-testid="terrain-panel">
      <PanelHead ws={ws} title="Terrain" />
      <h3>Elevation sources</h3>
      <GuideLink id="terrain" />
      <ul className="job-list" data-testid="elevation-sources">
        {sources.length === 0 && !online && <li className="muted">No elevation source. Add a DEM (GeoTIFF) to the project.</li>}
        {sources.map((s) => (
          <li key={s.id} className="job-item" data-testid="elevation-source" data-source={s.id}>
            <strong>{s.title}</strong>
            <dl className="kv compact">
              <div><dt>Spacing</dt><dd>{s.spacingLabel} ({s.spacingM[0]} × {s.spacingM[1]} m)</dd></div>
              <div><dt>Vertical</dt><dd data-testid="elevation-units">{s.verticalUnits ? UNIT[s.verticalUnits] : "units not recorded (asked when analysing)"}{s.verticalDatum ? `, ${s.verticalDatum}` : ", datum not recorded"}</dd></div>
              <div><dt>CRS</dt><dd>{s.crs.length > 30 ? "custom" : s.crs} · {s.width} × {s.height}</dd></div>
              <div><dt>Bounds</dt><dd>{s.bounds.map((v) => v.toFixed(4)).join(", ")}</dd></div>
            </dl>
            <p className="muted">{s.documentation}</p>
          </li>
        ))}
        {online && (
          <li className="job-item" data-testid="elevation-source" data-source={ONLINE_TERRAIN_ID}>
            <strong>Online: Terrain Tiles</strong>
            <p className="muted">The whole world, about 30 m cells (SRTM, Copernicus and other open elevation data on AWS). Needs a connection; sampled points are fetched as map tiles.</p>
          </li>
        )}
      </ul>
      {online && !terrainReadOnly && eo?.elevationForArea && (
        <div className="dem-get" data-testid="dem-get">
          <p className="muted small">
            For slope, aspect, hillshade, contours and watersheds anywhere, add the Copernicus DEM (30 m) for the current view to the project
            {elevationTooBig(ws.getState().mapApi?.bounds()) ? " (zoom in to at most 1° on each side first)" : ""}.
          </p>
          <button
            type="button"
            className="btn"
            disabled={demBusy || elevationTooBig(ws.getState().mapApi?.bounds())}
            data-testid="dem-get-btn"
            onClick={() => {
              setDemBusy(true);
              setDemMsg("Reading the elevation model…");
              void addElevationForView(ws)
                .then(() => setDemMsg(null))
                .catch((e) => setDemMsg(errorText(e)))
                .finally(() => setDemBusy(false));
            }}
          >
            {demBusy ? "Working…" : "Get elevation for this view"}
          </button>
          {demMsg && (
            <p className="service-message" role="status">
              {demMsg}
            </p>
          )}
        </div>
      )}

      <h3>Elevation profile</h3>
      <label className="field">
        Source
        <select aria-label="Profile source" value={source} onChange={(e) => setSource(e.target.value)}>
          {choices.map((s) => (
            <option key={s.id} value={s.id}>{s.title}</option>
          ))}
        </select>
      </label>
      <div className="mapping">
        <label className="field">Interval (m)<input type="number" min={1} value={interval} aria-label="Sampling interval" onChange={(e) => setInterval(e.target.value)} /></label>
        <label className="field">
          Interpolation
          <select aria-label="Interpolation" value={interp} onChange={(e) => setInterp(e.target.value as "bilinear" | "nearest")}>
            <option value="bilinear">Bilinear</option>
            <option value="nearest">Nearest cell</option>
          </select>
        </label>
      </div>
      <div className="catalog-actions">
        <button data-tip={drawing ? "Finish the line" : "Draw the profile line"} type="button" className={`btn ${drawing ? "active" : ""}`} data-testid="profile-draw" onClick={() => { if (!drawing) setLine([]); setDrawing(!drawing); }}>
          {drawing ? `Finish line (${line.length} points)` : "Draw a line on the map"}
        </button>
        <button data-tip="Compute the elevation profile" type="button" className="btn primary" disabled={line.length < 2 || drawing} data-testid="profile-run" onClick={() => void run()}>Profile</button>
      </div>
      {profile && (
        <div data-testid="profile-result">
          <ProfileChart p={profile} />
          <p className="muted" data-testid="profile-summary">
            {profile.lengthM.toFixed(1)} m · min {profile.minM?.toFixed(2) ?? "—"} m · max {profile.maxM?.toFixed(2) ?? "—"} m · up {profile.gainM.toFixed(1)} m · down {profile.lossM.toFixed(1)} m
          </p>
        </div>
      )}

      <h3>3D</h3>
      <label className="check">
        <input type="checkbox" checked={view3d.enabled} aria-label="3D view" data-testid="view3d-toggle" disabled={!choices.length} onChange={(e) => set3d({ enabled: e.target.checked, source: e.target.checked ? source3d() : view3d.source })} />
        3D view (drag with the right mouse button or Ctrl to tilt and turn)
      </label>
      {view3d.enabled && (
        <>
          <label className="field">
            Terrain from
            <select aria-label="Terrain source" value={view3d.source ?? ""} onChange={(e) => set3d({ source: e.target.value })}>
              {choices.map((s) => (
                <option key={s.id} value={s.id}>{s.title}</option>
              ))}
            </select>
          </label>
          <label className="field">
            Vertical exaggeration ({view3d.exaggeration.toFixed(1)}×)
            <input type="range" min={1} max={5} step={0.5} value={view3d.exaggeration} aria-label="Vertical exaggeration" onChange={(e) => set3d({ exaggeration: Number(e.target.value) })} />
          </label>
          <label className="check">
            <input type="checkbox" checked={view3d.buildings} aria-label="3D buildings" onChange={(e) => set3d({ buildings: e.target.checked })} />
            Buildings in 3D (from zoom {BUILDINGS_3D_MINZOOM})
          </label>
          <ul className="legend" data-testid="height-legend">
            <li><span className="swatch" style={{ background: "#c9a27e" }} /> Height mapped in OpenStreetMap</li>
            <li><span className="swatch" style={{ background: "#8fa9c4" }} /> Estimated: storeys × 3 m</li>
            <li><span className="swatch" style={{ background: "#d4d4d4" }} /> Height unknown (drawn flat)</li>
          </ul>
        </>
      )}
      {msg && <p className="service-message" role="status" data-testid="terrain-message">{msg}</p>}
    </section>
  );
}

/** Height of a building as shown in 3D, with how it is known. */
export function buildingHeight(p: Record<string, unknown>): { metres: number | null; source: "mapped" | "estimated" | "unknown" } {
  const h = Number(p.height);
  if (p.height !== undefined && p.height !== null && Number.isFinite(h)) return { metres: h, source: "mapped" };
  const l = Number(p.levels);
  if (p.levels !== undefined && p.levels !== null && Number.isFinite(l)) return { metres: l * 3, source: "estimated" };
  return { metres: null, source: "unknown" };
}
