import { useEffect, useMemo, useState } from "react";
import { addOutput, jobLabel, percent, refreshJobs, track } from "../analysis";
import { type AnalysisSpec, type InputRef, JOB_ACTIVE, type JobRecord, type RecipeRecord, type ToolDef, type ToolParam, type Unresolved, errorText } from "../data";
import { onlineAllowed, outsideRegion } from "../online";
import { chainMessage, needsOnline, onlineDescription, onlineHere, runOnline } from "../onlineAnalysis";
import { type Workspace, useWs } from "../store";
import { SeriesChart, type SeriesPoint } from "./Imagery";
import { ELEVATION_KEY, elevationTooBig, startElevation } from "./OsmData";
import { isActive, startDownload, useDownload } from "../downloads";
import { DownloadStatus } from "./DownloadStatus";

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

const POLICIES: Record<string, { label: string; choices: Array<[string, string]> }> = {
  invalid: { label: "Invalid geometries", choices: [["repair", "Repair them"], ["skip", "Leave them out"], ["fail", "Stop"]] },
  boundary: { label: "Points on a boundary", choices: [["include", "Count as inside"], ["exclude", "Count as outside"]] },
  collapse: { label: "Lower-dimension pieces", choices: [["drop", "Drop them"], ["keep", "Keep them"]] },
  duplicates: { label: "Duplicate join keys", choices: [["first", "Use the first row"], ["all", "One row per match"], ["fail", "Stop"]] },
  resampling: {
    label: "Rasters on another grid",
    choices: [["nearest", "Nearest neighbour"], ["bilinear", "Bilinear"], ["cubic", "Cubic"], ["average", "Average"], ["mode", "Most common value"]],
  },
  verticalUnits: { label: "DEM vertical units (if not recorded)", choices: [["m", "Metres"], ["ft", "Feet"], ["usFt", "US survey feet"]] },
  scaling: {
    label: "Files without scale/offset",
    choices: [["s2L2a", "Sentinel-2 L2A (baseline 04.00+)"], ["s2L2aLegacy", "Sentinel-2 L2A (before 04.00)"], ["landsatC2", "Landsat Collection 2"], ["asStored", "Use stored values"]],
  },
};

type Field = { name: string; type: string };
interface LayerChoice {
  value: string;
  label: string;
  geometry: string;
  fields: Field[];
}

function geomKind(t: string): string {
  const x = t.toLowerCase();
  if (x.includes("point")) return "point";
  if (x.includes("line")) return "line";
  if (x.includes("polygon")) return "polygon";
  return "any";
}

function fits(want: string, have: string): boolean {
  if (want === "raster" || have === "raster") return want === have || (want === "raster" && have === "any");
  return want === "any" || want === "table" || have === "any" || want === have;
}

function toRef(v: string): InputRef | undefined {
  if (v.startsWith("ud:")) return { kind: "dataset", id: v.slice(3) };
  if (v.startsWith("pub:")) return { kind: "public", logicalId: v.slice(4) };
  if (v.startsWith("step:")) return { kind: "step", step: Number(v.slice(5)) };
  return undefined;
}

interface Draft {
  spec: AnalysisSpec;
  label: string;
}

/** Tools (generated forms), chains and batches, job progress with cancel / retry, recipes. */
export function AnalyzePanel({ ws }: { ws: Workspace }) {
  const transport = useWs(ws, (s) => s.transport);
  const projectId = useWs(ws, (s) => s.projectId);
  const datasets = useWs(ws, (s) => s.datasets);
  const catalog = useWs(ws, (s) => s.catalog);
  const jobs = useWs(ws, (s) => s.jobs);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const api = transport.data?.jobs;
  const [tools, setTools] = useState<ToolDef[]>([]);
  const [q, setQ] = useState("");
  const [tool, setTool] = useState<ToolDef | null>(null);
  const [inputs, setInputs] = useState<Record<string, string>>({});
  const [lists, setLists] = useState<Record<string, string[]>>({});
  const [filters, setFilters] = useState<Record<string, string>>({});
  const [params, setParams] = useState<Record<string, unknown>>({});
  const [policy, setPolicy] = useState<Record<string, string>>({});
  const [inView, setInView] = useState(true);
  const [outputName, setOutputName] = useState("");
  const [batch, setBatch] = useState<string[] | null>(null);
  const [draft, setDraft] = useState<Draft[]>([]);
  const [msg, setMsg] = useState<string | null>(null);
  const [recipes, setRecipes] = useState<RecipeRecord[]>([]);
  const [recipeName, setRecipeName] = useState<Record<string, string>>({});
  const [replay, setReplay] = useState<{ recipe: RecipeRecord; unresolved?: Unresolved[]; chain?: string; expected?: Array<string | null> } | null>(null);
  const dem = useDownload(ws, ELEVATION_KEY);
  const demBusy = isActive(dem);
  const onlineRun = useDownload(ws, `analyze:${tool?.tool ?? ""}`);
  const online = useWs(ws, (s) => onlineAllowed(s));
  useWs(ws, (s) => s.doc.views[0]); // re-check where the map is when it moves
  const vb = ws.getState().mapApi?.bounds();
  const away = !!vb && outsideRegion([(vb[0] + vb[2]) / 2, (vb[1] + vb[3]) / 2], catalog.region.bbox);
  // Where the installed data does not reach, its layers have nothing for the view: say so.
  const tag = away ? "installed, another area" : "public";

  useEffect(() => {
    if (!api) return;
    void api.tools().then(setTools).catch((e) => setMsg(errorText(e)));
    void api.recipes(projectId).then(setRecipes).catch(() => undefined);
    void refreshJobs(ws).catch(() => undefined);
  }, [api, projectId, ws]);

  const layers: LayerChoice[] = useMemo(() => {
    const own = Object.values(datasets)
      .filter((d) => d.kind === "vector")
      .map((d) => ({ value: `ud:${d.id}`, label: d.name, geometry: geomKind(d.geometryType), fields: d.fields.map((f) => ({ name: f.name, type: f.type })) }));
    const rasters = Object.values(datasets)
      .filter((d) => d.kind === "raster")
      .map((d) => ({ value: `ud:${d.id}`, label: `${d.name}${d.time?.start ? ` (${d.time.start.slice(0, 10)})` : ""}`, geometry: "raster", fields: [] as Field[] }));
    const pub = catalog.datasets
      .filter((d) => d.features && d.kind === "vector")
      .map((d) => ({ value: `pub:${d.logicalId}`, label: `${d.title} (${tag})`, geometry: geomKind(d.geometryType ?? ""), fields: (d.attributes ?? []).map((a) => ({ name: a.name, type: a.type })) }));
    const dems = catalog.datasets
      .filter((d) => d.kind === "elevation" || d.kind === "population")
      .map((d) => ({ value: `pub:${d.logicalId}`, label: `${d.title} (${tag})`, geometry: "raster", fields: [] as Field[] }));
    return [...own, ...rasters, ...dems, ...pub];
  }, [datasets, catalog, tag]);

  if (!api) {
    return (
      <section className="panel" aria-label="Analyze">
        <PanelHead ws={ws} title="Analyze" />
        <p className="muted">Analysis is not available here.</p>
      </section>
    );
  }

  const choose = (t: ToolDef) => {
    setTool(t);
    setMsg(null);
    setBatch(null);
    setOutputName("");
    const p: Record<string, unknown> = {};
    for (const x of t.params) if (x.default !== undefined && x.default !== null) p[x.name] = x.default;
    setParams(p);
    setPolicy({});
    setFilters({});
    const first: Record<string, string> = {};
    // Outside the region, start from the project's own layers, never the installed ones.
    const usable = (c: LayerChoice) => !away || !c.value.startsWith("pub:");
    for (const i of t.inputs) {
      if (i.optional) continue;
      const c = choicesFor(i.geometry).find(usable);
      if (c) first[i.name] = c.value;
    }
    setInputs(first);
    setLists(Object.fromEntries(t.inputs.filter((i) => i.list).map((i) => [i.name, choicesFor(i.geometry).filter((c) => c.geometry === "raster" && usable(c)).slice(0, Math.max(i.min ?? 1, 1)).map((c) => c.value)])));
  };

  const choicesFor = (geometry: string): LayerChoice[] => {
    const steps = draft.map((d, n) => ({ value: `step:${n}`, label: `Result of step ${n + 1}: ${d.label}`, geometry: "any", fields: [] as Field[] }));
    return [...steps, ...layers.filter((l) => fits(geometry, l.geometry))];
  };

  const fieldsOf = (inputName?: string): Field[] => layers.find((l) => l.value === inputs[inputName ?? ""])?.fields ?? [];

  const buildSpec = (primaryOverride?: string): AnalysisSpec => {
    if (!tool) throw new Error("choose a tool");
    const spec: AnalysisSpec = { tool: tool.tool };
    tool.inputs.forEach((i, n) => {
      if (i.list) {
        const refs = (lists[i.name] ?? []).map(toRef).filter((r): r is InputRef => Boolean(r));
        if (refs.length < (i.min ?? 1)) throw new Error(`choose at least ${i.min ?? 1} ${i.label.toLowerCase()}`);
        spec[i.name] = refs;
        return;
      }
      const v = n === 0 && primaryOverride ? primaryOverride : inputs[i.name];
      const r = v ? toRef(v) : undefined;
      if (!r && !i.optional) {
        throw new Error(away ? `Choose ${i.label.toLowerCase()}: add a layer for this area first (Browse Data → Data for this area, a file, or drawing).` : `choose ${i.label.toLowerCase()}`);
      }
      if (r) spec[i.name] = r;
    });
    for (const p of tool.params) {
      const v = params[p.name];
      if (p.type === "point" && !p.optional && !Array.isArray(v)) throw new Error(`Choose the ${p.label.toLowerCase()}: Map centre, Click on the map, or type its longitude and latitude.`);
      if (v === undefined || v === "" || v === null) continue;
      if (p.type === "bands") spec[p.name] = String(v).split(",").map((x) => x.trim()).filter(Boolean);
      else if (p.type === "numbers") spec[p.name] = String(v).split(",").map((x) => Number(x.trim())).filter((x) => Number.isFinite(x));
      else spec[p.name] = p.type === "number" || p.type === "integer" ? Number(v) : v;
    }
    const options: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(policy)) if (v) options[k] = v;
    const primary = tool.inputs[0]?.name ?? "";
    if (filters[primary]?.trim()) options.filter = filters[primary]?.trim();
    const others = Object.fromEntries(Object.entries(filters).filter(([k, v]) => k !== primary && v.trim()));
    if (Object.keys(others).length) options.filters = others;
    if (inView) {
      const b = ws.getState().mapApi?.bounds();
      if (b) options.aoi = b;
    }
    if (outputName.trim()) options.outputName = outputName.trim();
    if (Object.keys(options).length) spec.options = options;
    return spec;
  };

  const dependsOn = (spec: AnalysisSpec): number[] =>
    Object.values(spec)
      .filter((v): v is InputRef => typeof v === "object" && v !== null && (v as InputRef).kind === "step")
      .map((v) => (v as { step: number }).step);

  const submit = async (body: Parameters<NonNullable<typeof api>["submit"]>[1]) => {
    setMsg(null);
    try {
      const r = await api.submit(projectId, body);
      track(ws, r.jobs);
      setMsg(`Started ${r.jobs.length === 1 ? "1 job" : `${r.jobs.length} jobs`}.`);
      return r;
    } catch (e) {
      setMsg(errorText(e));
      return null;
    }
  };

  const run = async () => {
    try {
      // Outside the installed region, travel and population tools use the online services.
      if (online && !batch?.length && !draft.length) {
        const spec = buildSpec() as AnalysisSpec & { tool: string };
        if (needsOnline(ws, spec)) {
          // Tracked like a download: the status stays while other panels are open.
          const routing = ["isochrone", "serviceArea", "odMatrix"].includes(spec.tool);
          setMsg(null);
          startDownload(ws, {
            key: `analyze:${spec.tool}`,
            label: tool?.title ?? spec.tool,
            panel: "analyze",
            bbox: spec.tool === "populationMap" ? (spec.options?.aoi as [number, number, number, number] | undefined) : undefined,
            text: routing ? "Asking the FOSSGIS route planner… (usually a few seconds)" : "Asking WorldPop… (usually 5–30 seconds)",
            run: async () => ({ text: await runOnline(ws, spec) }),
          });
          return;
        }
      }
      // Online tools run in this window, one at a time: not as steps of a chain or a batch.
      if (online && tool && (batch?.length || draft.length)) {
        const specs = batch?.length ? batch.map((v) => buildSpec(v)) : [...draft.map((d) => d.spec), buildSpec()];
        const hit = specs.find((sp) => needsOnline(ws, sp as AnalysisSpec & { tool: string }));
        if (hit) {
          const title = tools.find((t) => t.tool === hit.tool)?.title ?? hit.tool;
          setMsg(chainMessage(title));
          return;
        }
      }
      if (batch && batch.length > 0) {
        await submit({ name: `${tool?.title} × ${batch.length}`, maxParallel: 2, steps: batch.map((v) => ({ spec: buildSpec(v) })) });
        return;
      }
      if (draft.length > 0) {
        const all = [...draft, { spec: buildSpec(), label: tool?.title ?? "" }];
        const r = await submit({ name: all.map((d) => d.label).join(" → "), maxParallel: 1, steps: all.map((d) => ({ spec: d.spec, dependsOn: dependsOn(d.spec) })) });
        if (r) setDraft([]);
        return;
      }
      await submit({ name: tool?.title, steps: [{ spec: buildSpec() }] });
    } catch (e) {
      setMsg(errorText(e));
    }
  };

  /** Run a failed job again with an option set (answer to `choice_required`). */
  const answer = async (j: JobRecord, value: string) => {
    const key = (j.error?.param ?? "").replace(/^options\./, "");
    const spec: AnalysisSpec = JSON.parse(JSON.stringify(j.spec));
    spec.options = { ...(spec.options ?? {}), [key]: value };
    // A chain step: inputs from earlier steps become their (finished) output datasets.
    for (const [k, v] of Object.entries(spec)) {
      if (typeof v === "object" && v !== null && (v as InputRef).kind === "step") {
        const dep = jobs.find((x) => x.chain === j.chain && x.step === (v as { step: number }).step);
        const out = dep?.result?.outputs[0];
        if (!out) {
          setMsg("The earlier step has no result; retry the chain instead.");
          return;
        }
        spec[k] = { kind: "dataset", id: out };
      }
    }
    await submit({ name: `${jobLabel(j)} (${value})`, steps: [{ spec }] });
  };

  const act = async (fn: () => Promise<unknown>) => {
    setMsg(null);
    try {
      await fn();
      await refreshJobs(ws);
    } catch (e) {
      setMsg(errorText(e));
    }
  };

  const visibleTools = tools.filter((t) => `${t.title} ${t.description} ${t.group}`.toLowerCase().includes(q.toLowerCase()));
  const groups = [...new Set(visibleTools.map((t) => t.group))];
  const chains = new Map<string, JobRecord[]>();
  for (const j of jobs) if (j.chain) chains.set(j.chain, [...(chains.get(j.chain) ?? []), j]);

  return (
    <section className="panel analyze-panel" aria-label="Analyze" data-testid="analyze-panel">
      <PanelHead ws={ws} title="Analyze" />
      {online && away && (
        <div className="banner info small analyze-away" data-testid="analyze-away">
          <p>
            For this area, analyse the layers you add (Browse Data → Data for this area). Drive-time areas, service areas, travel
            matrices and population tools use online services here; terrain tools need elevation in the project.
          </p>
          {!readOnly && (
            <button
              type="button"
              className="link-btn"
              disabled={demBusy || elevationTooBig(ws.getState().mapApi?.bounds())}
              onClick={() => startElevation(ws, "analyze")}
              data-testid="analyze-get-dem"
            >
              {demBusy ? "Downloading elevation…" : elevationTooBig(ws.getState().mapApi?.bounds()) ? "Zoom in to get elevation for this view" : "Get elevation for this view"}
            </button>
          )}
          <DownloadStatus d={dem} testId="analyze-dem-status" />
        </div>
      )}
      {!tool && (
        <>
          <input type="search" placeholder="Search tools" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search tools" />
          {groups.map((g) => (
            <div key={g}>
              <h3>{g}</h3>
              <ul className="tool-list">
                {visibleTools.filter((t) => t.group === g).map((t) => (
                  <li key={t.tool}>
                    <button type="button" className="btn wide" disabled={readOnly} data-testid={`tool-${t.tool}`} title={t.description} onClick={() => choose(t)}>
                      {t.title}
                    </button>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </>
      )}
      {tool && (
        <form className="analysis-form" data-testid="analysis-form" onSubmit={(e) => { e.preventDefault(); void run(); }}>
          <div className="analysis-head">
            <h3>{tool.title}</h3>
            <button data-tip="Show every tool" type="button" className="link-btn" onClick={() => setTool(null)}>
              All tools
            </button>
          </div>
          <p className="muted" data-testid="tool-description">
            {(online && onlineHere(ws, tool.tool) && onlineDescription(tool.tool, away)) || tool.description}
          </p>
          {draft.length > 0 && (
            <ol className="chain-draft" aria-label="Chain steps" data-testid="chain-draft">
              {draft.map((d, n) => (
                <li key={n}>{d.label}</li>
              ))}
              <li className="muted">{tool.title} (this step)</li>
            </ol>
          )}
          {tool.inputs.filter((i) => i.list).map((i) => (
            <fieldset key={i.name} className="analysis-input" data-testid={`list-${i.name}`}>
              <legend>{i.label}</legend>
              {choicesFor(i.geometry).map((c) => {
                const sel = lists[i.name] ?? [];
                const at = sel.indexOf(c.value);
                return (
                  <label key={c.value} className="check">
                    <input type="checkbox" checked={at >= 0} aria-label={c.label} onChange={(e) => setLists({ ...lists, [i.name]: e.target.checked ? [...sel, c.value] : sel.filter((x) => x !== c.value) })} />
                    {at >= 0 ? <strong>{String.fromCharCode(97 + at)}</strong> : null} {c.label}
                  </label>
                );
              })}
              {choicesFor(i.geometry).length === 0 && <span className="muted">No rasters in this project yet.</span>}
            </fieldset>
          ))}
          {tool.inputs.filter((i) => !i.list).map((i, n) => (
            <fieldset key={i.name} className="analysis-input">
              <label className="field">
                {i.label}
                <select value={inputs[i.name] ?? ""} aria-label={i.label} onChange={(e) => setInputs({ ...inputs, [i.name]: e.target.value })}>
                  {i.optional && <option value="">None</option>}
                  {!i.optional && !inputs[i.name] && <option value="">Choose a layer…</option>}
                  {choicesFor(i.geometry).map((c) => (
                    <option key={c.value} value={c.value}>
                      {c.label}
                    </option>
                  ))}
                </select>
              </label>
              {away && !choicesFor(i.geometry).some((c) => !c.value.startsWith("pub:")) && (
                <p className="warning small" data-testid={`no-own-${i.name}`}>
                  {i.geometry === "raster"
                    ? "No raster of yours here yet. For terrain tools use Get elevation for this view above; for imagery, search scenes in Browse Data."
                    : `No ${i.geometry === "any" || i.geometry === "table" ? "" : `${i.geometry} `}layer of yours here yet. Add one from Browse Data → Data for this area, import a file, or draw one.`}
                </p>
              )}
              {away && inputs[i.name]?.startsWith("pub:") && (
                <p className="warning small" data-testid={`installed-${i.name}`}>
                  This installed layer covers another area: it has nothing for this view.
                </p>
              )}
              {i.geometry !== "raster" && (
                <input value={filters[i.name] ?? ""} placeholder={'Filter, e.g. "class" = \'primary\''} aria-label={`${i.label} filter`} onChange={(e) => setFilters({ ...filters, [i.name]: e.target.value })} />
              )}
              {n === 0 && (
                <label className="check">
                  <input type="checkbox" checked={batch !== null} onChange={(e) => setBatch(e.target.checked ? [] : null)} data-testid="batch-toggle" />
                  Run once for each of several layers (batch)
                </label>
              )}
              {n === 0 && batch !== null && (
                <div className="batch-list" data-testid="batch-list">
                  {layers.filter((l) => fits(i.geometry, l.geometry)).map((l) => (
                    <label key={l.value} className="check">
                      <input type="checkbox" checked={batch.includes(l.value)} onChange={(e) => setBatch(e.target.checked ? [...batch, l.value] : batch.filter((x) => x !== l.value))} />
                      {l.label}
                    </label>
                  ))}
                </div>
              )}
            </fieldset>
          ))}
          {tool.params.map((p) => (
            <ParamField key={p.name} p={p} ws={ws} value={params[p.name]} fields={fieldsOf(p.of)} onChange={(v) => setParams({ ...params, [p.name]: v })} />
          ))}
          {tool.options.filter((o) => POLICIES[o]).map((o) => {
            const pol = POLICIES[o];
            if (!pol) return null;
            return (
              <label key={o} className="field">
                {pol.label}
                <select value={policy[o] ?? ""} aria-label={pol.label} onChange={(e) => setPolicy({ ...policy, [o]: e.target.value })}>
                  <option value="">Ask me if it happens</option>
                  {pol.choices.map(([v, l]) => (
                    <option key={v} value={v}>
                      {l}
                    </option>
                  ))}
                </select>
              </label>
            );
          })}
          <label className="check">
            <input type="checkbox" checked={inView} onChange={(e) => setInView(e.target.checked)} />
            Only features in the current map view{tool.inputs.some((i) => i.geometry === "raster") ? " (rasters: cut to the view)" : ""}
          </label>
          <label className="field">
            Result name (optional)
            <input value={outputName} onChange={(e) => setOutputName(e.target.value)} aria-label="Result name" />
          </label>
          <div className="catalog-actions">
            <button data-tip="Start the analysis" type="submit" className="btn primary" data-testid="analysis-run">
              {draft.length > 0 ? `Run chain (${draft.length + 1} steps)` : batch ? `Run batch (${batch.length})` : "Run"}
            </button>
            {!batch && (
              <button data-tip="Chain another tool after this one"
                type="button"
                className="btn"
                data-testid="analysis-add-step"
                onClick={() => {
                  try {
                    const spec = buildSpec();
                    if (online && needsOnline(ws, spec as AnalysisSpec & { tool: string })) {
                      setMsg(chainMessage(tool.title));
                      return;
                    }
                    setDraft([...draft, { spec, label: tool.title }]);
                    setTool(null);
                    setMsg("Step added. Choose the next tool; its input can be this step's result.");
                  } catch (e) {
                    setMsg(errorText(e));
                  }
                }}
              >
                Add as step, then choose the next tool
              </button>
            )}
            {draft.length > 0 && (
              <button data-tip="Drop the unsaved chain" type="button" className="link-btn" onClick={() => setDraft([])}>
                Discard chain
              </button>
            )}
          </div>
        </form>
      )}
      {tool && <DownloadStatus d={onlineRun} testId="analysis-online" />}
      {msg && (
        <p className="service-message" role="status" data-testid="analysis-message">
          {msg}
        </p>
      )}
      <h3>Jobs</h3>
      <ul className="job-list" aria-label="Jobs" data-testid="job-list">
        {jobs.length === 0 && <li className="muted">No analysis has run in this project yet.</li>}
        {jobs.slice(0, 30).map((j) => (
          <JobItem key={j.id} j={j} chain={j.chain ? chains.get(j.chain) : undefined} onAct={act} onAnswer={answer} ws={ws} recipeName={recipeName} setRecipeName={setRecipeName} onSaved={(r) => setRecipes([r, ...recipes])} />
        ))}
      </ul>
      <h3>Recipes</h3>
      <ul className="job-list" aria-label="Recipes" data-testid="recipe-list">
        {recipes.length === 0 && <li className="muted">Save a finished job or chain to run it again with the same inputs.</li>}
        {recipes.map((r) => (
          <li key={r.id} className="job-item" data-testid="recipe-item">
            <strong>{r.name}</strong> <span className="muted">· {r.definition.steps.length} step(s) · {r.definition.engine.split(" ")[0]}</span>
            <span className="row-actions">
              <button data-tip="Run this recipe again"
                type="button"
                className="link-btn"
                data-testid="recipe-replay"
                onClick={() =>
                  act(async () => {
                    const res = await api.replay(r.id);
                    if (res.unresolved?.length) setReplay({ recipe: r, unresolved: res.unresolved });
                    else if (res.jobs) {
                      track(ws, res.jobs);
                      setReplay({ recipe: r, chain: res.chain?.id, expected: res.expectedDigests });
                    }
                  })
                }
              >
                Run again
              </button>
              <button data-tip="Delete this recipe" type="button" className="link-btn danger" onClick={() => act(async () => { await api.deleteRecipe(r.id); setRecipes(recipes.filter((x) => x.id !== r.id)); })}>
                Delete
              </button>
            </span>
          </li>
        ))}
      </ul>
      {replay?.unresolved && (
        <div className="replay-resolve" data-testid="replay-unresolved">
          <p>Before “{replay.recipe.name}” can run again:</p>
          <ul>
            {replay.unresolved.map((u) => (
              <li key={u.key}>
                {u.message}
                {u.choices.map((c) => (
                  <button
                    key={c.value}
                    type="button"
                    className="btn"
                    onClick={() =>
                      act(async () => {
                        const res = await api.replay(replay.recipe.id, Object.fromEntries((replay.unresolved ?? []).map((x) => [x.key, x.key === u.key ? c.value : "current"])));
                        if (res.jobs) {
                          track(ws, res.jobs);
                          setReplay({ recipe: replay.recipe, chain: res.chain?.id, expected: res.expectedDigests });
                        }
                      })
                    }
                  >
                    {c.label}
                  </button>
                ))}
              </li>
            ))}
          </ul>
        </div>
      )}
      {replay?.chain && <ReplayStatus jobs={jobs.filter((j) => j.chain === replay.chain)} expected={replay.expected ?? []} />}
    </section>
  );
}

function ParamField({ p, value, fields, onChange, ws }: { p: ToolParam; value: unknown; fields: Field[]; onChange: (v: unknown) => void; ws: Workspace }) {
  const label = p.unit ? `${p.label} (${p.unit})` : p.label;
  switch (p.type) {
    case "point": {
      const v = (value as [number, number] | undefined) ?? undefined;
      const centre = () => {
        const b = ws.getState().mapApi?.bounds();
        if (b) onChange([Number(((b[0] + b[2]) / 2).toFixed(6)), Number(((b[1] + b[3]) / 2).toFixed(6))]);
      };
      return (
        <fieldset className="field">
          <legend>{label}</legend>
          <div className="mapping">
            <input type="number" step="any" placeholder="Longitude" aria-label={`${p.label} longitude`} value={v?.[0] ?? ""} onChange={(e) => onChange([Number(e.target.value), v?.[1] ?? 0])} />
            <input type="number" step="any" placeholder="Latitude" aria-label={`${p.label} latitude`} value={v?.[1] ?? ""} onChange={(e) => onChange([v?.[0] ?? 0, Number(e.target.value)])} />
          </div>
          <button data-tip="Use the map centre" type="button" className="link-btn" onClick={centre}>Map centre</button>{" "}
          <button data-tip="Pick a point on the map" type="button" className="link-btn" onClick={() => ws.setState({ pick: (q) => onChange([Number(q[0].toFixed(6)), Number(q[1].toFixed(6))]) })}>
            Click on the map
          </button>
        </fieldset>
      );
    }
    case "classes": {
      const rows = (value as Array<{ min?: number; max?: number; value: number }> | undefined) ?? [];
      const num = (s: string) => (s.trim() === "" ? undefined : Number(s));
      return (
        <fieldset className="field" data-testid="classes-editor">
          <legend>{label} (min ≤ value &lt; max; leave empty for no bound)</legend>
          {rows.map((r, n) => (
            <div key={n} className="mapping">
              <input aria-label={`Class ${n + 1} minimum`} placeholder="min" value={r.min ?? ""} onChange={(e) => onChange(rows.map((x, k) => (k === n ? { ...x, min: num(e.target.value) } : x)))} />
              <input aria-label={`Class ${n + 1} maximum`} placeholder="max" value={r.max ?? ""} onChange={(e) => onChange(rows.map((x, k) => (k === n ? { ...x, max: num(e.target.value) } : x)))} />
              <input aria-label={`Class ${n + 1} value`} placeholder="value" value={r.value} onChange={(e) => onChange(rows.map((x, k) => (k === n ? { ...x, value: Number(e.target.value) } : x)))} />
              <button type="button" className="icon-btn" aria-label={`Remove class ${n + 1}`} onClick={() => onChange(rows.filter((_, k) => k !== n))}>×</button>
            </div>
          ))}
          <button data-tip="Add a value class" type="button" className="link-btn" onClick={() => onChange([...rows, { value: rows.length + 1 }])}>Add class</button>
        </fieldset>
      );
    }
    case "bands":
    case "numbers":
      return (
        <label className="field">
          {label}
          <input value={value === undefined || value === null ? "" : String(value)} aria-label={p.label} onChange={(e) => onChange(e.target.value)} />
        </label>
      );
    case "boolean":
      return (
        <label className="check">
          <input type="checkbox" checked={Boolean(value)} onChange={(e) => onChange(e.target.checked)} aria-label={p.label} />
          {p.label}
        </label>
      );
    case "select":
      return (
        <label className="field">
          {label}
          <select value={String(value ?? "")} aria-label={p.label} onChange={(e) => onChange(e.target.value || undefined)}>
            {(p.default === null || p.default === undefined) && <option value="">Choose…</option>}
            {(p.options ?? []).map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </label>
      );
    case "field":
      return (
        <label className="field">
          {label}
          <select value={String(value ?? "")} aria-label={p.label} onChange={(e) => onChange(e.target.value || undefined)}>
            <option value="">{p.optional ? "None" : "Choose…"}</option>
            {fields.map((f) => (
              <option key={f.name} value={f.name}>
                {f.name}
              </option>
            ))}
          </select>
        </label>
      );
    case "fields": {
      const list = (value as string[] | undefined) ?? [];
      return (
        <fieldset className="field">
          <legend>{label}</legend>
          {fields.length === 0 && <span className="muted">No fields</span>}
          {fields.map((f) => (
            <label key={f.name} className="check">
              <input type="checkbox" checked={list.includes(f.name)} onChange={(e) => onChange(e.target.checked ? [...list, f.name] : list.filter((x) => x !== f.name))} />
              {f.name}
            </label>
          ))}
        </fieldset>
      );
    }
    case "aggregates": {
      const list = (value as Array<{ field?: string; fn: string }> | undefined) ?? [];
      return (
        <fieldset className="field">
          <legend>{label}</legend>
          {list.map((a, n) => (
            <div key={n} className="mapping">
              <select value={a.fn} aria-label={`Summary ${n + 1} function`} onChange={(e) => onChange(list.map((x, k) => (k === n ? { ...x, fn: e.target.value } : x)))}>
                {["count", "sum", "mean", "min", "max", "first"].map((f) => (
                  <option key={f} value={f}>
                    {f}
                  </option>
                ))}
              </select>
              <select value={a.field ?? ""} aria-label={`Summary ${n + 1} field`} onChange={(e) => onChange(list.map((x, k) => (k === n ? { ...x, field: e.target.value || undefined } : x)))}>
                <option value="">(rows)</option>
                {fields.map((f) => (
                  <option key={f.name} value={f.name}>
                    {f.name}
                  </option>
                ))}
              </select>
              <button type="button" className="icon-btn" aria-label={`Remove summary ${n + 1}`} onClick={() => onChange(list.filter((_, k) => k !== n))}>
                ×
              </button>
            </div>
          ))}
          <button data-tip="Add a summary field" type="button" className="link-btn" onClick={() => onChange([...list, { fn: "count" }])}>
            Add summary
          </button>
        </fieldset>
      );
    }
    default:
      return (
        <label className="field">
          {label}
          <input
            type={p.type === "text" ? "text" : "number"}
            step={p.type === "integer" ? 1 : "any"}
            value={value === undefined || value === null ? "" : String(value)}
            aria-label={p.label}
            onChange={(e) => onChange(e.target.value === "" ? undefined : e.target.value)}
          />
        </label>
      );
  }
}

function JobItem({
  j,
  chain,
  onAct,
  onAnswer,
  ws,
  recipeName,
  setRecipeName,
  onSaved,
}: {
  j: JobRecord;
  chain?: JobRecord[];
  onAct: (fn: () => Promise<unknown>) => Promise<void>;
  onAnswer: (j: JobRecord, value: string) => Promise<void>;
  ws: Workspace;
  recipeName: Record<string, string>;
  setRecipeName: (v: Record<string, string>) => void;
  onSaved: (r: RecipeRecord) => void;
}) {
  const api = ws.getState().transport.data?.jobs;
  const pct = percent(j);
  const active = JOB_ACTIVE.includes(j.state);
  const steps = chain?.length ?? 1;
  // "Save as recipe" sits on the last step of a chain whose steps all succeeded.
  const last = !chain || chain.every((x) => (x.step ?? 0) <= (j.step ?? 0));
  const saveable = last && j.chain && (chain ?? [j]).every((x) => x.state === "succeeded");
  return (
    <li className={`job-item state-${j.state}`} data-testid="job-item" data-state={j.state} data-job={j.id} data-tool={j.spec.tool}>
      <div>
        <strong>{j.result?.outputName ?? jobLabel(j)}</strong>
        <span className="muted">
          {steps > 1 ? ` · step ${(j.step ?? 0) + 1}/${steps}` : ""} · {j.state.replace("_", " ")}
          {j.generation > 1 ? ` · attempt ${j.generation}` : ""}
          {j.class === "slow" ? " · long job" : ""}
        </span>
      </div>
      {active && (
        <div className="job-progress">
          <progress max={100} value={pct ?? undefined} aria-label={`${jobLabel(j)} progress`} />
          <span className="muted">{j.progress.stage}{pct !== null ? ` ${pct}%` : ""}</span>
        </div>
      )}
      {j.state === "succeeded" && j.result && (
        <p className="muted" data-testid="job-result">
          {j.result.kind === "raster" ? (j.spec.tool === "kde" ? "Density surface" : "Raster") : `${j.result.featureCount.toLocaleString()} features`} · {j.result.seconds} s
          {Object.entries(j.result.stats).filter(([, v]) => typeof v === "number").slice(0, 3).map(([k, v]) => ` · ${k} ${Number(v).toLocaleString()}`).join("")}
        </p>
      )}
      {j.state === "succeeded" && typeof j.result?.stats.label === "string" && (
        <p className="muted" data-testid="job-label">{j.result.stats.label}</p>
      )}
      {j.state === "succeeded" && Array.isArray(j.result?.stats.series) && (
        <SeriesChart points={j.result.stats.series as SeriesPoint[]} title={`${String(j.result.stats.measure ?? "value")} over time`} />
      )}
      {j.error && j.state !== "succeeded" && (
        <p className={j.state === "failed" ? "import-result error" : "muted"} data-testid="job-error">
          {j.error.message}
          {j.error.action ? `. ${j.error.action}` : ""}
        </p>
      )}
      {j.error?.code === "choice_required" && (
        <div className="catalog-actions">
          {(j.error.choices ?? []).map((c) => (
            <button key={c.value} type="button" className="btn" data-testid="job-choice" onClick={() => void onAnswer(j, c.value)}>
              {c.label}
            </button>
          ))}
        </div>
      )}
      <span className="row-actions">
        {active && api && (
          <button data-tip="Stop this job" type="button" className="link-btn" data-testid="job-cancel" disabled={j.state === "cancel_requested"} onClick={() => onAct(() => api.cancel(j.id))}>
            {j.state === "cancel_requested" ? "Stopping…" : "Cancel"}
          </button>
        )}
        {(j.state === "failed" || j.state === "cancelled") && api && j.error?.code !== "choice_required" && (
          <button data-tip="Run this job again" type="button" className="link-btn" data-testid="job-retry" onClick={() => onAct(async () => { track(ws, []); ws.setState({ trackedJobs: [...ws.getState().trackedJobs, j.id] }); return api.retry(j.id); })}>
            Retry
          </button>
        )}
        {j.state === "succeeded" && j.result?.outputs[0] && (
          <button data-tip="Add the result to the map" type="button" className="link-btn" data-testid="job-add" onClick={() => onAct(() => addOutput(ws, j))}>
            Show on map
          </button>
        )}
      </span>
      {saveable && api && j.chain && (
        <div className="mapping">
          <input value={recipeName[j.chain] ?? ""} placeholder="Recipe name" aria-label="Recipe name" onChange={(e) => setRecipeName({ ...recipeName, [j.chain as string]: e.target.value })} />
          <button data-tip="Save these steps to run again"
            type="button"
            className="btn"
            data-testid="recipe-save"
            onClick={() =>
              onAct(async () => {
                const r = await api.saveRecipe(ws.getState().projectId, (recipeName[j.chain as string] ?? "").trim() || (j.result?.outputName ?? "Recipe"), j.chain as string);
                onSaved(r);
              })
            }
          >
            Save as recipe
          </button>
        </div>
      )}
    </li>
  );
}

function ReplayStatus({ jobs, expected }: { jobs: JobRecord[]; expected: Array<string | null> }) {
  if (jobs.length === 0) return null;
  const done = jobs.every((j) => j.state === "succeeded");
  const failed = jobs.some((j) => j.state === "failed" || j.state === "cancelled");
  const same = done && jobs.every((j) => j.result && j.step !== null && (expected[j.step] ?? j.result.digest) === j.result.digest);
  return (
    <p className={`service-message ${failed ? "error" : ""}`} role="status" data-testid="replay-result">
      {failed ? "The replay did not finish." : done ? (same ? "Replayed: identical results (same digests)." : "Replayed: the results differ from the recipe run.") : "Replaying…"}
    </p>
  );
}
