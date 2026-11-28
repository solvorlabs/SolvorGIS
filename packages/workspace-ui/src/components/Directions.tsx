/**
 * Directions UI: place inputs (search and coordinates), routes with ordered stops, a separate
 * stop-order optimizer, unreachable legs, data age, the route's elevation profile, and
 * reachable areas (isochrones or exact service areas) with an optional WorldPop estimate.
 *
 * Outside the installed routing graph (and with online services allowed), routes, stop order
 * and drive-time areas come from the public FOSSGIS Valhalla server, place inputs add online
 * search results, and the route profile reads online elevation tiles.
 */
import { useEffect, useRef, useState } from "react";
import { track } from "../analysis";
import {
  type CoordCandidate,
  type JobRecord,
  type LocationInfo,
  type Objective,
  type OptimizeResult,
  type Profile,
  type RouteResult,
  type SearchHit,
  type TravelMode,
  errorText,
  formatDistance,
  formatMinutes,
} from "../data";
import { notify } from "../notify";
import { onlineAllowed, onlineProfile, outsideRegion, searchPlaces } from "../online";
import { WORLDPOP_LABEL, defaultPopulationYear, populationByZone } from "../onlinePopulation";
import { FIX_THE_MAP, ONLINE_ROUTING_LABEL, ONLINE_ROUTING_TERMS, onlineIsochrones, onlineOptimize, onlineRoute } from "../onlineRouting";
import { type PlaceRef, type Workspace, useWs } from "../store";
import { importFeatures } from "../userdata";
import { ProfileChart } from "./Terrain";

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

const MODES: Array<[TravelMode, string]> = [
  ["car", "Car"],
  ["walk", "Walk"],
  ["bike", "Bicycle"],
];

export function dateOnly(ts: string | undefined): string {
  if (!ts) return "unknown date";
  const d = new Date(ts);
  return Number.isNaN(d.getTime()) ? ts : d.toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
}

interface Suggestion {
  key: string;
  label: string;
  hint: string;
  place: PlaceRef;
  note?: string;
}

/** Search-as-you-type place input: places, addresses and coordinates; or a map click. */
export function PlaceInput({ ws, label, value, onChange, testId }: { ws: Workspace; label: string; value: PlaceRef | null; onChange: (p: PlaceRef | null) => void; testId?: string }) {
  const api = useWs(ws, (s) => s.transport.data?.location);
  const projectId = useWs(ws, (s) => s.projectId);
  const online = useWs(ws, (s) => onlineAllowed(s));
  const regionBox = useWs(ws, (s) => s.catalog.region.bbox);
  const [text, setText] = useState(value?.label ?? "");
  const [open, setOpen] = useState(false);
  const [items, setItems] = useState<Suggestion[]>([]);
  const [message, setMessage] = useState<string | null>(null);
  const [active, setActive] = useState(0);
  const seq = useRef(0);
  useEffect(() => setText(value?.label ?? ""), [value]);
  useEffect(() => {
    if ((!api && !online) || !open || text.trim().length < 2 || text === value?.label) {
      setItems([]);
      return;
    }
    const n = ++seq.current;
    const t = setTimeout(() => {
      const b = ws.getState().mapApi?.bounds();
      const near: [number, number] | undefined = b ? [(b[0] + b[2]) / 2, (b[1] + b[3]) / 2] : undefined;
      const coords = api && /\d/.test(text) ? api.coordinates(text).catch(() => null) : Promise.resolve(null);
      const local: Promise<{ hits: SearchHit[]; message?: string }> = api
        ? api.search(projectId, { q: text, near, limit: 6 }).catch((e) => ({ hits: [] as SearchHit[], message: errorText(e) }))
        : Promise.resolve({ hits: [] });
      // Online place search when the installed index has nothing, or the map is elsewhere.
      const remote = local.then((r) => (online && (r.hits.length === 0 || (near && outsideRegion(near, regionBox))) ? searchPlaces(text, near, 5).catch(() => []) : []));
      void Promise.all([local, coords, remote]).then(([r, c, o]) => {
        if (n !== seq.current) return; // a newer query replaced this one
        const out: Suggestion[] = (c?.candidates ?? []).map((x: CoordCandidate, i) => ({
          key: `c${i}`,
          label: x.display.decimal,
          hint: `${x.interpretation}${x.conversion ? ` · ${x.conversion}` : ""}`,
          place: { lon: x.lon, lat: x.lat, label: x.display.decimal },
        }));
        for (const h of r.hits) out.push({ key: `p${h.id}`, label: h.label, hint: h.category, place: { lon: h.lon, lat: h.lat, label: h.name }, note: h.partial });
        for (const p of o) out.push({ key: `o${p.id}`, label: p.label, hint: `${p.category} · online`, place: { lon: p.lon, lat: p.lat, label: p.name } });
        setItems(out);
        setActive(0);
        setMessage(out.length ? null : (r.message ?? "No matches"));
      });
    }, 180);
    return () => clearTimeout(t);
  }, [api, open, text, projectId, value, ws, online, regionBox]);
  const choose = (s: Suggestion | undefined) => {
    if (!s) return;
    onChange(s.place);
    setText(s.place.label);
    setOpen(false);
  };
  return (
    <div className="place-input" data-testid={testId}>
      <label className="field">
        {label}
        <input
          value={text}
          placeholder="Search a place or address, or type coordinates"
          aria-label={label}
          aria-autocomplete="list"
          aria-expanded={open && items.length > 0}
          onFocus={() => setOpen(true)}
          onBlur={() => setTimeout(() => setOpen(false), 150)}
          onChange={(e) => {
            setText(e.target.value);
            setOpen(true);
            if (!e.target.value) onChange(null);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") setActive((a) => Math.min(a + 1, items.length - 1));
            else if (e.key === "ArrowUp") setActive((a) => Math.max(a - 1, 0));
            else if (e.key === "Enter") choose(items[active]);
            else if (e.key === "Escape") setOpen(false);
          }}
        />
      </label>
      {open && (items.length > 0 || message) && (
        <ul className="suggestions" role="listbox" aria-label={`${label} suggestions`}>
          {items.map((s, i) => (
            <li key={s.key} role="option" aria-selected={i === active} className={i === active ? "active" : ""} onMouseDown={(e) => (e.preventDefault(), choose(s))}>
              <span>{s.label}</span> <span className="muted">{s.hint}</span>
              {s.note && <div className="muted small">{s.note}</div>}
            </li>
          ))}
          {items.length === 0 && message && <li className="muted">{message}</li>}
        </ul>
      )}
      <button data-tip="Pick the place on the map"
        type="button"
        className="link-btn"
        onClick={() => {
          ws.getState().announce(`Click the map to set ${label.toLowerCase()}.`);
          ws.setState({ pick: (q) => onChange({ lon: Number(q[0].toFixed(6)), lat: Number(q[1].toFixed(6)), label: `${q[1].toFixed(5)}, ${q[0].toFixed(5)}` }) });
        }}
      >
        Pick on map
      </button>
    </div>
  );
}

function legOverlay(r: RouteResult, stops: PlaceRef[]) {
  return {
    stops,
    legs: r.legs.map((l) => ({
      reachable: l.reachable,
      shape: l.reachable ? l.shape : ([[stops[l.from]?.lon ?? 0, stops[l.from]?.lat ?? 0], [stops[l.to]?.lon ?? 0, stops[l.to]?.lat ?? 0]] as Array<[number, number]>),
    })),
  };
}

export function DirectionsPanel({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const stops = useWs(ws, (s) => s.routeStops);
  const jobs = useWs(ws, (s) => s.jobs);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const online = useWs(ws, (s) => onlineAllowed(s));
  const region = useWs(ws, (s) => s.catalog.region);
  useWs(ws, (s) => s.doc.views[0]); // re-check where the map is when it moves
  const api = transport.data?.location;
  const [info, setInfo] = useState<LocationInfo | null>(null);
  const [mode, setMode] = useState<TravelMode>("car");
  const [objective, setObjective] = useState<Objective>("fastest");
  const [keepFirst, setKeepFirst] = useState(true);
  const [keepLast, setKeepLast] = useState(true);
  const [result, setResult] = useState<RouteResult | null>(null);
  const [opt, setOpt] = useState<OptimizeResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [profile, setProfile] = useState<Profile | null>(null);
  // reachable area
  const [origin, setOrigin] = useState<PlaceRef | null>(null);
  const [contours, setContours] = useState("5, 10");
  const [method, setMethod] = useState<"isochrone" | "serviceArea">("serviceArea");
  const [withPop, setWithPop] = useState(true);
  const [areaJobs, setAreaJobs] = useState<string[]>([]);
  const [areaMsg, setAreaMsg] = useState<string | null>(null);
  const [areaBusy, setAreaBusy] = useState(false);
  const [onlinePop, setOnlinePop] = useState<{ year: number; rows: Array<{ minutes: number; people: number | null }> } | null>(null);

  useEffect(() => {
    if (!api) return;
    void api.info(projectId).then(setInfo).catch((e) => setError(errorText(e)));
  }, [api, projectId]);

  const setStops = (next: Array<PlaceRef | null>) => ws.setState({ routeStops: next });
  const filled = stops.filter((s): s is PlaceRef => !!s);
  // Where the installed routing graph reaches; elsewhere the online service is used.
  const graphBox = info?.routing?.bbox ?? null;
  const needsOnline = (pts: Array<{ lon: number; lat: number }>) => online && (!graphBox || pts.some((p) => outsideRegion([p.lon, p.lat], graphBox)));
  const vb = ws.getState().mapApi?.bounds();
  const viewAway = !!vb && outsideRegion([(vb[0] + vb[2]) / 2, (vb[1] + vb[3]) / 2], graphBox ?? region.bbox);

  const show = (r: RouteResult, used: PlaceRef[]) => {
    setResult(r);
    ws.setState({ overlay: { ...legOverlay(r, used), place: null } });
    const all = r.legs.flatMap((l) => l.shape);
    if (all.length) {
      const xs = all.map((p) => p[0]);
      const ys = all.map((p) => p[1]);
      ws.getState().mapApi?.fitBounds([Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)]);
    }
    ws.getState().announce(r.reachable ? `Route: ${formatDistance(r.distanceM)}, ${formatMinutes(r.minutes)}.` : `Route has ${r.unreachableLegs} unreachable leg(s).`);
  };

  const route = async () => {
    if (filled.length < 2) return;
    const remote = needsOnline(filled);
    if (!api && !remote) return;
    setBusy(true);
    setError(null);
    setOpt(null);
    setProfile(null);
    try {
      const pts = filled.map((s) => ({ lon: s.lon, lat: s.lat, name: s.label }));
      show(remote || !api ? await onlineRoute(pts, mode, objective) : await api.route(projectId, { stops: pts, mode, objective }), filled);
    } catch (e) {
      setResult(null);
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const optimize = async () => {
    if (filled.length < 3) return;
    const remote = needsOnline(filled);
    if (!api && !remote) return;
    setBusy(true);
    setError(null);
    setProfile(null);
    try {
      const pts = filled.map((s) => ({ lon: s.lon, lat: s.lat, name: s.label }));
      const o = remote || !api ? await onlineOptimize(pts, mode, objective) : await api.optimize(projectId, { stops: pts, mode, objective, keepFirst, keepLast });
      setOpt(o);
      const ordered = o.order.map((i) => filled[i] as PlaceRef);
      setStops(ordered);
      show(o.route, ordered);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const elevation = async () => {
    const eo = transport.data?.eo;
    if (!result) return;
    const line = result.legs.flatMap((l) => l.shape);
    if (online && (result.data.source === "online" || !eo?.profile)) {
      try {
        setProfile(await onlineProfile(line, 30));
      } catch (e) {
        setError(errorText(e));
      }
      return;
    }
    if (!eo?.profile || !eo.terrainSources) return;
    try {
      const src = (await eo.terrainSources(projectId))[0];
      if (!src) throw new Error("no elevation source is installed");
      setProfile(await eo.profile(projectId, { line, intervalM: 30, interpolation: "bilinear", source: src.id }));
    } catch (e) {
      setError(errorText(e));
    }
  };

  const reachable = async () => {
    const japi = transport.data?.jobs;
    const o = origin ?? filled[0];
    if (!o) return;
    const cs = contours.split(",").map((x) => Number(x.trim())).filter((x) => Number.isFinite(x) && x > 0);
    if (needsOnline([o]) || !japi) {
      if (!online) return;
      setError(null);
      setAreaBusy(true);
      setAreaMsg("Asking the online route service…");
      setOnlinePop(null);
      try {
        const fc = await onlineIsochrones([o.lon, o.lat], mode, cs);
        if (withPop) {
          setAreaMsg("Counting people (WorldPop)…");
          const year = defaultPopulationYear();
          const p = await populationByZone(fc, year);
          for (const z of p.zones) {
            const f = fc.features[z.index];
            if (f) f.properties = { ...f.properties, population: z.total === null ? null : Math.round(z.total), pop_year: year };
          }
          setOnlinePop({ year, rows: p.zones.map((z) => ({ minutes: Number(fc.features[z.index]?.properties.minutes), people: z.total })).sort((a, b) => a.minutes - b.minutes) });
        }
        setAreaMsg("Adding to the project…");
        const used = fc.features.map((f) => f.properties.minutes as number).sort((a, b) => a - b);
        const name = `Reachable in ${used.join(", ")} min (${mode}) from ${o.label}`.slice(0, 120);
        const r = await importFeatures(ws, fc, name, "reachable-area.geojson", { style: { color: "#3b82c4", outlineColor: "#1f5f99" }, opacity: 0.45 });
        setAreaMsg(null);
        const box = r.dataset.bbox;
        notify(`Added: ${name}`, { tone: "success", action: box ? { label: "Zoom to it", run: () => ws.getState().mapApi?.fitBounds(box) } : undefined });
      } catch (e) {
        setAreaMsg(errorText(e));
      } finally {
        setAreaBusy(false);
      }
      return;
    }
    const base = { origin: [o.lon, o.lat], mode, contours: cs };
    const first = method === "isochrone" ? { tool: "isochrone", ...base } : { tool: "serviceArea", ...base, footprintM: withPop ? 50 : undefined };
    const steps: Array<{ spec: Record<string, unknown>; dependsOn?: number[] }> = [{ spec: { ...first, options: { outputName: `${method === "isochrone" ? "Isochrones" : "Catchment"} ${cs.join(", ")} min (${mode}) from ${o.label}` } } }];
    if (withPop) steps.push({ spec: { tool: "population", zones: { kind: "step", step: 0 }, fields: ["total"], options: { outputName: `Population within ${cs.join(", ")} min (${mode}) of ${o.label}` } }, dependsOn: [0] });
    setError(null);
    try {
      const r = await japi.submit(projectId, { name: `Reachable area from ${o.label}`, steps: steps as never });
      track(ws, r.jobs);
      setAreaJobs(r.jobs.map((j) => j.id));
    } catch (e) {
      setError(errorText(e));
    }
  };

  if (!api && !online) {
    return (
      <section className="panel" aria-label="Directions">
        <PanelHead ws={ws} title="Directions" />
        <p className="muted">Routing is not available here.</p>
      </section>
    );
  }
  const reachOrigin = origin ?? filled[0];
  const reachRemote = online && (reachOrigin ? needsOnline([reachOrigin]) : viewAway || !graphBox);
  const areaState: JobRecord[] = areaJobs.map((id) => jobs.find((j) => j.id === id)).filter((j): j is JobRecord => !!j);
  const popJob = areaState.find((j) => j.spec.tool === "population");
  return (
    <section className="panel" aria-label="Directions" data-testid="directions-panel">
      <PanelHead ws={ws} title="Directions" />
      {online && (viewAway || (!info?.routing && info)) && (
        <p className="banner info small" data-testid="route-online-note">
          {info?.routing ? "Where the installed roads do not reach, routes" : "Routes"} and drive-time areas come from the public {ONLINE_ROUTING_LABEL} server: fair use, no
          guarantee it is available.{" "}
          <a href={ONLINE_ROUTING_TERMS} target="_blank" rel="noreferrer">
            Terms
          </a>
        </p>
      )}
      {info?.routing ? (
        <p className="muted small" data-testid="route-data-age">
          Installed roads: {info.routing.region} (+{(info.routing.bufferM / 1000).toFixed(0)} km edge buffer), OpenStreetMap {dateOnly(info.routing.osmTimestamp)} · {info.routing.timeModel}
        </p>
      ) : (
        info && !online && <p className="banner warning">{info.missing.find((m) => m.product === "routing")?.reason ?? "No routing graph on this device."}</p>
      )}
      <ol className="stops">
        {stops.map((s, i) => (
          <li key={i} className="stop">
            <PlaceInput ws={ws} label={i === 0 ? "From" : i === stops.length - 1 ? "To" : `Stop ${i + 1}`} value={s} testId={`stop-${i}`} onChange={(p) => setStops(stops.map((x, k) => (k === i ? p : x)))} />
            <div className="stop-tools">
              <button type="button" className="icon-btn" aria-label={`Move stop ${i + 1} up`} disabled={i === 0} onClick={() => setStops(stops.map((x, k) => (k === i - 1 ? stops[i] ?? null : k === i ? stops[i - 1] ?? null : x)))}>↑</button>
              <button type="button" className="icon-btn" aria-label={`Move stop ${i + 1} down`} disabled={i === stops.length - 1} onClick={() => setStops(stops.map((x, k) => (k === i + 1 ? stops[i] ?? null : k === i ? stops[i + 1] ?? null : x)))}>↓</button>
              <button type="button" className="icon-btn" aria-label={`Remove stop ${i + 1}`} disabled={stops.length <= 2} onClick={() => setStops(stops.filter((_, k) => k !== i))}>×</button>
            </div>
          </li>
        ))}
      </ol>
      <button data-tip="Add another stop" type="button" className="link-btn" onClick={() => setStops([...stops, null])} disabled={stops.length >= (info?.routing?.limits.stops ?? 50)}>
        Add stop
      </button>
      <fieldset className="field">
        <legend>Travel mode</legend>
        {MODES.map(([m, l]) => (
          <label key={m} className="check">
            <input type="radio" name="route-mode" checked={mode === m} onChange={() => setMode(m)} /> {l}
          </label>
        ))}
      </fieldset>
      <fieldset className="field">
        <legend>Optimise for</legend>
        <label className="check">
          <input type="radio" name="route-objective" checked={objective === "fastest"} onChange={() => setObjective("fastest")} /> Fastest (travel time)
        </label>
        <label className="check">
          <input type="radio" name="route-objective" checked={objective === "shortest"} onChange={() => setObjective("shortest")} /> Shortest (distance)
        </label>
      </fieldset>
      <div className="row">
        <button data-tip="Calculate the route" type="button" className="btn primary" disabled={busy || filled.length < 2} onClick={() => void route()}>
          Route
        </button>
        <button data-tip="Find a shorter order of the stops" type="button" className="btn" disabled={busy || filled.length < 3} onClick={() => void optimize()} title="Find a better order of the stops">
          Optimise stop order
        </button>
      </div>
      <div className="row small">
        <label className="check">
          <input type="checkbox" checked={keepFirst} onChange={(e) => setKeepFirst(e.target.checked)} /> Keep first stop first
        </label>
        <label className="check">
          <input type="checkbox" checked={keepLast} onChange={(e) => setKeepLast(e.target.checked)} /> Keep last stop last
        </label>
      </div>
      {error && <p className="banner warning" role="alert">{error}</p>}
      {opt && (
        <p className="muted small" data-testid="optimize-result">
          {opt.improved ? `New order: ${opt.order.map((i) => i + 1).join(" → ")}` : "The given order is already the best found."} ({opt.method}) — {opt.methodNote}
        </p>
      )}
      {result && (
        <div className="route-result" data-testid="route-result" data-distance={result.distanceM} data-minutes={result.minutes} data-reachable={result.reachable}>
          <p>
            <strong>{formatDistance(result.distanceM)}</strong> · <strong>{formatMinutes(result.minutes)}</strong> by {MODES.find((m) => m[0] === result.mode)?.[1].toLowerCase()} ({result.objective})
          </p>
          <ol className="legs">
            {result.legs.map((l) => (
              <li key={l.from} className={l.reachable ? "" : "unreachable"} data-testid="route-leg" data-reachable={l.reachable}>
                {l.reachable ? `${filled[l.from]?.label ?? `Stop ${l.from + 1}`} → ${filled[l.to]?.label ?? `Stop ${l.to + 1}`}: ${formatDistance(l.distanceM ?? 0)}, ${formatMinutes(l.minutes ?? 0)}` : `Unreachable: ${l.reason}`}
              </li>
            ))}
          </ol>
          {result.warnings.map((w) => (
            <p key={w} className="muted small">{w}</p>
          ))}
          {result.data.source === "online" ? (
            <p className="muted small" data-testid="route-online-source">
              Route from {ONLINE_ROUTING_LABEL}, typical speeds without live traffic. Map data © OpenStreetMap contributors.{" "}
              <a href={FIX_THE_MAP} target="_blank" rel="noreferrer">
                Report a map error
              </a>
            </p>
          ) : (
            <p className="muted small">
              Data: OpenStreetMap {dateOnly(result.data.osmTimestamp)} ({result.data.osmRevision}), graph {result.data.graphVersion}, Valhalla {result.data.valhalla.split(":").pop()}
            </p>
          )}
          <button data-tip="Show elevation along the route" type="button" className="link-btn" onClick={() => void elevation()}>
            Elevation profile of the route
          </button>
          {profile && <ProfileChart p={profile} />}
        </div>
      )}
      {!readOnly && (transport.data?.jobs || (online && transport.data)) && (
        <details className="reach" open>
          <summary>Reachable area and population</summary>
          <PlaceInput ws={ws} label="Origin (default: first stop)" value={origin} onChange={setOrigin} testId="reach-origin" />
          <label className="field">
            Minutes (comma-separated, up to 4)
            <input value={contours} onChange={(e) => setContours(e.target.value)} aria-label="Minutes" />
          </label>
          {reachRemote ? (
            <p className="muted small" data-testid="reach-online-note">
              Here: approximate drive-time areas from {ONLINE_ROUTING_LABEL}, up to 120 minutes. Exact reachable roads need region data.
            </p>
          ) : null}
          {reachRemote && (
            <label className="check">
              <input type="checkbox" checked={withPop} onChange={(e) => setWithPop(e.target.checked)} /> Estimate population ({WORLDPOP_LABEL})
            </label>
          )}
          {reachRemote && onlinePop && (
            <div data-testid="reach-online-population">
              <ul>
                {onlinePop.rows.map((r) => (
                  <li key={r.minutes} data-testid="reach-population-row" data-contour={r.minutes} data-people={r.people ?? ""}>
                    Within {r.minutes} min: <strong>{r.people === null ? "no data" : Math.round(r.people).toLocaleString()}</strong> people
                  </li>
                ))}
              </ul>
              <p className="muted small">WorldPop {onlinePop.year}; a 100 m cell counts when its centre is inside the area.</p>
            </div>
          )}
          {reachRemote ? null : (
            <>
              <label className="field">
                Method
                <select value={method} onChange={(e) => setMethod(e.target.value as "isochrone" | "serviceArea")} aria-label="Method">
                  <option value="serviceArea">Reachable roads (exact), as a 50 m footprint</option>
                  <option value="isochrone">Isochrone polygons (approximate contours)</option>
                </select>
              </label>
              <label className="check">
                <input type="checkbox" checked={withPop} onChange={(e) => setWithPop(e.target.checked)} /> Estimate population (WorldPop {info?.population?.defaultYear ?? ""})
              </label>
            </>
          )}
          <button data-tip="Area reachable within the time" type="button" className="btn" disabled={!(origin ?? filled[0]) || areaBusy} onClick={() => void reachable()} data-testid="reach-go">
            {areaBusy ? "Working…" : "Find reachable area"}
          </button>
          {areaMsg && (
            <p className="service-message" role="status" data-testid="reach-message">
              {areaMsg}
            </p>
          )}
          {areaState.map((j) => (
            <p key={j.id} className="muted small" data-testid="reach-job" data-state={j.state}>
              {j.spec.tool}: {j.state}
              {j.error ? ` — ${j.error.message}` : ""}
            </p>
          ))}
          {popJob?.result && (
            <div data-testid="reach-population">
              <ul>
                {((popJob.result.stats.perZone as Array<{ label: string; contour?: number; values: Record<string, number | null> }> | undefined) ?? []).map((z) => (
                  <li key={z.label} data-testid="reach-population-row" data-contour={z.contour ?? ""} data-people={z.values.total ?? ""}>
                    {z.contour !== undefined && z.contour !== null ? `Within ${z.contour} min` : z.label}: <strong>{Math.round(Number(z.values.total ?? 0)).toLocaleString()}</strong> people
                  </li>
                ))}
              </ul>
              <p className="muted small">
                {String(popJob.result.stats.product ?? "")}, {String(popJob.result.stats.year ?? "")}
              </p>
              <p className="muted small">{String(popJob.result.stats.rule ?? "")}. {popJob.result.warnings.join(" ")}</p>
            </div>
          )}
        </details>
      )}
    </section>
  );
}
