/**
 * Phase 6 UI: WorldPop population — year and field selectors (only the fields present in the
 * downloaded product), count or density maps, and estimated population inside polygons with
 * the source product, year, units and boundary rule shown with the result.
 */
import { useEffect, useMemo, useState } from "react";
import { track } from "../analysis";
import { type JobRecord, type LocationInfo, errorText } from "../data";
import { onlineAllowed, outsideRegion } from "../online";
import { type Workspace, useWs } from "../store";
import { OnlinePopulation } from "./OnlinePopulation";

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

export function PopulationPanel({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const datasets = useWs(ws, (s) => s.datasets);
  const catalog = useWs(ws, (s) => s.catalog);
  const jobs = useWs(ws, (s) => s.jobs);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const [info, setInfo] = useState<LocationInfo | null>(null);
  const [year, setYear] = useState<number | null>(null);
  const [field, setField] = useState("total");
  const [style, setStyle] = useState<"count" | "density">("count");
  const [zones, setZones] = useState("");
  const [fields, setFields] = useState<string[]>(["total"]);
  const [submitted, setSubmitted] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const loc = transport.data?.location;
  const japi = transport.data?.jobs;
  const online = useWs(ws, (s) => onlineAllowed(s));
  useWs(ws, (s) => s.doc.views[0]); // re-check where the map is when it moves
  const vb = ws.getState().mapApi?.bounds();
  const away = !!vb && outsideRegion([(vb[0] + vb[2]) / 2, (vb[1] + vb[3]) / 2], catalog.region.bbox);

  useEffect(() => {
    if (!loc) return;
    void loc
      .info(projectId)
      .then((i) => {
        setInfo(i);
        setYear(i.population?.defaultYear ?? null);
      })
      .catch((e) => setError(errorText(e)));
  }, [loc, projectId]);

  const pop = info?.population;
  const yearFields = useMemo(() => pop?.years.find((y) => y.year === year)?.fields ?? [], [pop, year]);
  const allFields = useMemo(() => {
    const m = new Map<string, string>();
    for (const y of pop?.years ?? []) for (const f of y.fields) m.set(f.id, f.label);
    return [...m.entries()];
  }, [pop]);
  useEffect(() => {
    if (!yearFields.some((f) => f.id === field)) setField("total");
    setFields((fs) => {
      const kept = fs.filter((f) => yearFields.some((x) => x.id === f));
      return kept.length ? kept : ["total"];
    });
  }, [yearFields, field]);

  const polygons = useMemo(() => {
    const own = Object.values(datasets)
      .filter((d) => d.kind === "vector" && d.geometryType.toLowerCase().includes("polygon"))
      .map((d) => ({ value: `ud:${d.id}`, label: d.name }));
    const pub = catalog.datasets.filter((d) => d.features && d.geometryType === "polygon").map((d) => ({ value: `pub:${d.logicalId}`, label: `${d.title} (public)` }));
    return [...own, ...pub];
  }, [datasets, catalog]);

  const submit = async (spec: Record<string, unknown>, name: string) => {
    if (!japi) return;
    setError(null);
    try {
      const r = await japi.submit(projectId, { name, steps: [{ spec: { ...spec, options: { outputName: name } } as never }] });
      track(ws, r.jobs);
      setSubmitted((s) => [...r.jobs.map((j) => j.id), ...s]);
    } catch (e) {
      setError(errorText(e));
    }
  };

  if (!loc) {
    return (
      <section className="panel" aria-label="Population">
        <PanelHead ws={ws} title="Population" />
        {online ? <OnlinePopulation ws={ws} /> : <p className="muted">Population data is not available here.</p>}
      </section>
    );
  }
  const mine: JobRecord[] = submitted.map((id) => jobs.find((j) => j.id === id)).filter((j): j is JobRecord => !!j);
  const fieldLabel = (id: string) => allFields.find((f) => f[0] === id)?.[1] ?? id;
  return (
    <section className="panel" aria-label="Population" data-testid="population-panel">
      <PanelHead ws={ws} title="Population" />
      {online && (away || (!pop && info)) && <OnlinePopulation ws={ws} />}
      {away && pop && <h3>Installed population ({catalog.region.name} only)</h3>}
      {!pop && info && !online && <p className="banner warning">{info.missing.find((m) => m.product === "population")?.reason ?? "No population product on this device."}</p>}
      {pop && (
        <>
          <p className="muted small" data-testid="population-source">
            {pop.product} · {pop.resolution} · {pop.units} · {pop.licence}. {pop.attribution}
          </p>
          <label className="field">
            Year
            <select value={year ?? ""} onChange={(e) => setYear(Number(e.target.value))} aria-label="Year">
              {pop.years.map((y) => (
                <option key={y.year} value={y.year}>
                  {y.year}
                </option>
              ))}
            </select>
          </label>
          <label className="field">
            Field
            <select value={field} onChange={(e) => setField(e.target.value)} aria-label="Field">
              {allFields.map(([id, label]) => {
                const has = yearFields.some((f) => f.id === id);
                return (
                  <option key={id} value={id} disabled={!has}>
                    {label}
                    {has ? "" : ` (not in the ${year} product)`}
                  </option>
                );
              })}
            </select>
          </label>
          <fieldset className="field">
            <legend>Style</legend>
            <label className="check">
              <input type="radio" name="pop-style" checked={style === "count"} onChange={() => setStyle("count")} /> People per cell (100 m)
            </label>
            <label className="check">
              <input type="radio" name="pop-style" checked={style === "density"} onChange={() => setStyle("density")} /> People per km²
            </label>
          </fieldset>
          {!readOnly && (
            <button data-tip="Add a population map layer" type="button" className="btn primary" onClick={() => void submit({ tool: "populationMap", year, field, style }, `Population ${fieldLabel(field)} ${year} (${style === "count" ? "per cell" : "per km²"})`)}>
              Add population map
            </button>
          )}
          <h3>Population in areas</h3>
          <label className="field">
            Areas
            <select value={zones} onChange={(e) => setZones(e.target.value)} aria-label="Areas">
              <option value="">Choose a polygon layer…</option>
              {polygons.map((p) => (
                <option key={p.value} value={p.value}>
                  {p.label}
                </option>
              ))}
            </select>
          </label>
          <fieldset className="field">
            <legend>Fields</legend>
            {yearFields.map((f) => (
              <label key={f.id} className="check">
                <input type="checkbox" checked={fields.includes(f.id)} onChange={(e) => setFields(e.target.checked ? [...fields, f.id] : fields.filter((x) => x !== f.id))} /> {f.label}
              </label>
            ))}
          </fieldset>
          <p className="muted small">Cells on an area's edge count with the share of their area inside it, so splitting an area never adds or loses people.</p>
          {!readOnly && (
            <button data-tip="Total people in the areas"
              type="button"
              className="btn"
              disabled={!zones || fields.length === 0}
              onClick={() => {
                const ref = zones.startsWith("ud:") ? { kind: "dataset", id: zones.slice(3) } : { kind: "public", logicalId: zones.slice(4) };
                void submit({ tool: "population", zones: ref, year, fields }, `Population ${year} in ${polygons.find((p) => p.value === zones)?.label ?? "areas"}`);
              }}
            >
              Estimate population
            </button>
          )}
        </>
      )}
      {error && <p className="banner warning" role="alert">{error}</p>}
      {mine.map((j) => (
        <div key={j.id} className="job-note" data-testid="population-job" data-state={j.state}>
          <p className="small">
            {j.result?.outputName ?? j.spec.tool}: {j.state}
            {j.error ? ` — ${j.error.message}` : ""}
          </p>
          {j.result && j.spec.tool === "population" && (
            <p className="small" data-testid="population-total" data-total={String(j.result.stats.total ?? "")}>
              Total {fieldLabel(String((j.spec.fields as string[] | undefined)?.[0] ?? "total")).toLowerCase()}: <strong>{Math.round(Number(j.result.stats.total ?? 0)).toLocaleString()}</strong> people in {String(j.result.stats.zones)} areas ({String(j.result.stats.product)} {String(j.result.stats.year)})
            </p>
          )}
          {j.result && j.spec.tool === "populationMap" && (
            <p className="small muted">
              {Math.round(Number(j.result.stats.totalPeople ?? 0)).toLocaleString()} people on the map extent · {String(j.result.stats.units)}
            </p>
          )}
        </div>
      ))}
    </section>
  );
}
