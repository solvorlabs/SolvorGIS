/**
 * App dialogs: Settings, About, Report a problem, Basemaps and guides. `openDialog(kind)` opens one from anywhere;
 * the host draws it over everything, traps focus and closes on Escape.
 */
import type { CatalogDataset } from "@solvor/contracts";
import { version as mapLibreVersion } from "maplibre-gl/package.json";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import notices from "../../../../docs/licences/THIRD_PARTY_NOTICES.md?raw";
import { copyText } from "../clipboard";
import { buildReport, errorLog, hostInfo, saveReport } from "../diagnostics";
import { extStore } from "../extstore";
import { errorText } from "../data";
import { change } from "../history";
import { notify } from "../notify";
import { BrandMark } from "../StartScreen";
import { type Workspace, useWs } from "../store";
import { THEME_LABEL, type ThemePref, setThemePref, useThemePref } from "../theme";
import { setTooltipsEnabled, tooltipsEnabled } from "../tooltip";
import { setTourHidden, tourHidden } from "./Tour";
import { BasemapDialogBody, type BasemapTab } from "./Basemaps";
import { GuideBody } from "./Guides";
import { GUIDES, guideById } from "../guides";
import { PROVIDERS } from "../basemaps";

const GUIDES_FOR_INDEX = () => GUIDES;

export type DialogKind = "settings" | "about" | "report" | "basemaps" | "guide";

const dialog = extStore<{ kind: DialogKind; context?: string } | null>(null);

/** Open a dialog. `context`: the report text ("Layers stopped working: …"), the Basemaps tab, or the guide id. */
export function openDialog(kind: DialogKind, context?: string): void {
  dialog.set({ kind, context });
}

export function closeDialog(): void {
  dialog.set(null);
}

export function DialogHost({ ws }: { ws?: Workspace | null }) {
  const d = dialog.use();
  if (!d) return null;
  if (d.kind === "settings") return <SettingsDialog ws={ws ?? null} />;
  if (d.kind === "about") return <AboutDialog ws={ws ?? null} />;
  if (d.kind === "basemaps") return ws ? <BasemapsDialog ws={ws} tab={(d.context as BasemapTab | undefined) ?? "styles"} /> : null;
  if (d.kind === "guide") return <GuideDialog id={d.context} />;
  return <ReportDialog ws={ws ?? null} context={d.context} />;
}

function BasemapsDialog({ ws, tab }: { ws: Workspace; tab: BasemapTab }) {
  const [t, setT] = useState<BasemapTab>(tab);
  useEffect(() => setT(tab), [tab]);
  return (
    <Modal
      title="Basemaps"
      wide
      testid="basemaps-dialog"
      footer={
        <>
          <span />
          <button type="button" className="btn primary" onClick={closeDialog}>
            Done
          </button>
        </>
      }
    >
      <BasemapDialogBody ws={ws} tab={t} setTab={setT} />
    </Modal>
  );
}

function GuideDialog({ id }: { id: string | undefined }) {
  return (
    <Modal
      title={guideById(id)?.title ?? "Guide"}
      testid="guide-dialog"
      footer={
        <>
          <button type="button" className="link-btn" onClick={() => openDialog("guide", "__list")}>
            All guides
          </button>
          <button type="button" className="btn primary" onClick={closeDialog}>
            Close
          </button>
        </>
      }
    >
      {id === "__list" ? <GuideIndex /> : <GuideBody id={id} />}
    </Modal>
  );
}

function GuideIndex() {
  return (
    <ul className="guide-list">
      {GUIDES_FOR_INDEX().map((g) => (
        <li key={g.id}>
          <button type="button" className="link-btn" onClick={() => openDialog("guide", g.id)}>
            {g.title}
          </button>
          <span className="muted"> · {g.where}</span>
        </li>
      ))}
    </ul>
  );
}

// ------------------------------------------------------------------ frame

function Modal({ title, wide, children, footer, testid }: { title: string; wide?: boolean; children: ReactNode; footer: ReactNode; testid: string }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const restore = document.activeElement as HTMLElement | null;
    const first = box.current?.querySelector<HTMLElement>("input, select, textarea, button:not(.modal-close)");
    first?.focus({ preventScroll: true });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopImmediatePropagation();
        closeDialog();
      } else if (e.key === "Tab" && box.current) {
        const f = [...box.current.querySelectorAll<HTMLElement>("button, input, select, textarea, summary, a[href]")].filter((x) => !x.hasAttribute("disabled") && x.offsetParent !== null);
        const a = f[0];
        const z = f[f.length - 1];
        if (!a || !z) return;
        if (e.shiftKey && document.activeElement === a) {
          e.preventDefault();
          z.focus();
        } else if (!e.shiftKey && document.activeElement === z) {
          e.preventDefault();
          a.focus();
        }
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      restore?.focus?.({ preventScroll: true });
    };
  }, []);
  return (
    <div className="modal-backdrop" onPointerDown={(e) => e.target === e.currentTarget && closeDialog()}>
      <div ref={box} className={`modal ${wide ? "wide" : ""}`} role="dialog" aria-modal="true" aria-labelledby="modal-title" data-testid={testid}>
        <header className="modal-head">
          <h2 id="modal-title">{title}</h2>
          <button type="button" className="icon-btn modal-close" aria-label="Close" data-tip="Close (Esc)" onClick={closeDialog}>
            ×
          </button>
        </header>
        <div className="modal-body">{children}</div>
        <footer className="modal-foot">{footer}</footer>
      </div>
    </div>
  );
}

function Choice<T extends string>({ legend, name, value, options, onChange, disabled }: { legend: string; name: string; value: T; options: Array<{ value: T; label: string }>; onChange: (v: T) => void; disabled?: boolean }) {
  return (
    <fieldset className="choice" disabled={disabled}>
      <legend>{legend}</legend>
      <div className="choice-row">
        {options.map((o) => (
          <label key={o.value} className={`choice-opt ${value === o.value ? "on" : ""}`}>
            <input type="radio" name={name} value={o.value} checked={value === o.value} onChange={() => onChange(o.value)} />
            {o.label}
          </label>
        ))}
      </div>
    </fieldset>
  );
}

// ------------------------------------------------------------------ settings

function SettingsDialog({ ws }: { ws: Workspace | null }) {
  const theme = useThemePref();
  const [tips, setTips] = useState(tooltipsEnabled);
  const [tour, setTour] = useState(() => !tourHidden());
  const host = hostInfo();
  const [full, setFull] = useState(() => host.fullscreen?.startup ?? false);
  return (
    <Modal
      title="Settings"
      testid="settings-dialog"
      footer={
        <>
          <span className="modal-links">
            <button type="button" className="link-btn" onClick={() => openDialog("about")}>
              About Solvor GIS
            </button>
            <button type="button" className="link-btn" onClick={() => openDialog("report")}>
              Report a problem
            </button>
          </span>
          <button type="button" className="btn primary" onClick={closeDialog}>
            Done
          </button>
        </>
      }
    >
      <p className="muted modal-lede">Changes apply right away.</p>
      <section className="settings-group" aria-labelledby="set-look">
        <h3 id="set-look">Appearance</h3>
        <Choice<ThemePref>
          legend="Theme"
          name="set-theme"
          value={theme}
          options={(Object.keys(THEME_LABEL) as ThemePref[]).map((k) => ({ value: k, label: k === "system" ? "Same as system" : THEME_LABEL[k] }))}
          onChange={setThemePref}
        />
        <label className="check">
          <input
            type="checkbox"
            checked={tips}
            data-testid="set-tooltips"
            onChange={(e) => {
              setTips(e.target.checked);
              setTooltipsEnabled(e.target.checked);
            }}
          />
          Show tooltips on buttons
        </label>
      </section>
      {ws && <ProjectUnits ws={ws} />}
      <section className="settings-group" aria-labelledby="set-start">
        <h3 id="set-start">When Solvor GIS starts</h3>
        <label className="check">
          <input
            type="checkbox"
            checked={tour}
            data-testid="set-tour"
            onChange={(e) => {
              setTour(e.target.checked);
              setTourHidden(!e.target.checked);
            }}
          />
          Show the product tour
        </label>
        {host.fullscreen && (
          <label className="check">
            <input
              type="checkbox"
              checked={full}
              data-testid="set-fullscreen"
              onChange={(e) => {
                setFull(e.target.checked);
                host.fullscreen?.set(e.target.checked);
              }}
            />
            Open full screen (F11 switches at any time)
          </label>
        )}
      </section>
    </Modal>
  );
}

function ProjectUnits({ ws }: { ws: Workspace }) {
  const prefs = useWs(ws, (s) => s.doc.coordinatePreferences);
  const readOnly = useWs(ws, (s) => s.readOnly);
  const units = prefs?.distanceUnits ?? "metric";
  const display = prefs?.display ?? "decimal_degrees";
  const set = (patch: Record<string, string>) => change(ws, "Units change", (d) => ({ ...d, coordinatePreferences: { ...d.coordinatePreferences, ...patch } as typeof d.coordinatePreferences }));
  return (
    <section className="settings-group" aria-labelledby="set-units">
      <h3 id="set-units">Units and coordinates</h3>
      <p className="muted">Saved with this project, so everyone who opens it sees the same units.</p>
      <Choice
        legend="Distances and areas"
        name="set-dist"
        value={units}
        disabled={readOnly}
        options={[
          { value: "metric", label: "Metric (m, km, ha)" },
          { value: "imperial", label: "Imperial (ft, mi, ac)" },
        ]}
        onChange={(v) => set({ distanceUnits: v })}
      />
      <Choice
        legend="Coordinates"
        name="set-coord"
        value={display}
        disabled={readOnly}
        options={[
          { value: "decimal_degrees", label: "Decimal degrees" },
          { value: "dms", label: "Degrees, minutes, seconds" },
        ]}
        onChange={(v) => set({ display: v })}
      />
    </section>
  );
}

// ------------------------------------------------------------------ about

/** Rows of the generated notices table: package, version, licence. */
function nativeNotices(): Array<[string, string, string]> {
  return notices
    .split(/\r?\n/)
    .filter((l) => /^\|\s*[a-z0-9]/i.test(l) && !/^\|\s*Package\s*\|/i.test(l))
    .map((l) => l.split("|").slice(1, 4).map((c) => c.trim()) as [string, string, string]);
}

const WEB_NOTICES: Array<[string, string, string]> = [
  ["MapLibre GL JS", mapLibreVersion, "BSD-3-Clause"],
  ["React", "19", "MIT"],
  ["Zustand", "5", "MIT"],
  ["PMTiles", "4", "BSD-3-Clause"],
  ["Protomaps basemaps", "5.7", "BSD-3-Clause"],
  ["GeographicLib", "2", "MIT"],
  ["Overpass typeface", "5", "OFL-1.1"],
];

function dataSources(datasets: CatalogDataset[]): Array<{ provider: string; licence: string; attribution: string }> {
  const seen = new Map<string, { provider: string; licence: string; attribution: string }>();
  for (const d of datasets) {
    const key = `${d.provider}|${d.licence}`;
    if (!seen.has(key)) seen.set(key, { provider: d.provider, licence: d.licence, attribution: d.attribution });
  }
  return [...seen.values()];
}

/** Check for a signed update when asked; install it (the app restarts) or say why not. */
function UpdateCheck({ updates }: { updates: NonNullable<ReturnType<typeof hostInfo>["updates"]> }) {
  const [state, setState] = useState<{ busy?: "check" | "install"; text?: string; version?: string; error?: boolean }>({});
  const check = () => {
    setState({ busy: "check", text: "Checking for updates…" });
    updates
      .check()
      .then((r) => setState(r.available ? { text: `Version ${r.available.version} is available (you have ${r.current}).`, version: r.available.version } : { text: `You have the latest version (${r.current}).` }))
      .catch((e) => setState({ text: errorText(e), error: true }));
  };
  const install = () => {
    setState({ ...state, busy: "install", text: "Downloading and checking the signed update… The app restarts when it is installed." });
    updates.install().catch((e) => setState({ text: errorText(e), error: true }));
  };
  return (
    <div className="about-update" data-testid="about-update">
      <button type="button" className="btn" disabled={!!state.busy} onClick={check} data-testid="update-check">
        {state.busy === "check" ? "Checking…" : "Check for updates"}
      </button>
      {state.version && !state.busy && (
        <button type="button" className="btn primary" onClick={install} data-testid="update-install">
          Install version {state.version} and restart
        </button>
      )}
      {state.text && (
        <p className={state.error ? "warning small" : "muted small"} role="status" data-testid="update-status">
          {state.text}
        </p>
      )}
      <p className="muted small">Updates are signed; a failed update leaves this version as it is. Your projects are kept, and a project opened by a newer version stays readable here.</p>
    </div>
  );
}

function AboutDialog({ ws }: { ws: Workspace | null }) {
  const host = hostInfo();
  const catalog = ws?.getState().catalog ?? null;
  const sources = useMemo(() => dataSources(catalog?.datasets ?? []), [catalog]);
  const native = useMemo(nativeNotices, []);
  return (
    <Modal
      title="About Solvor GIS"
      wide
      testid="about-dialog"
      footer={
        <>
          <button type="button" className="link-btn" onClick={() => openDialog("report")}>
            Report a problem
          </button>
          <span className="modal-links">
            <button type="button" className="btn" onClick={() => void copyText(aboutText(host, catalog?.id, catalog?.version), "Version details")}>
              Copy version details
            </button>
            <button type="button" className="btn primary" onClick={closeDialog}>
              Close
            </button>
          </span>
        </>
      }
    >
      <div className="about-head">
        <BrandMark size={44} />
        <div>
          <p className="about-name">
            {host.app} <span className="about-short">(SGIS)</span>
          </p>
          <p className="muted" data-testid="about-version">
            Version {host.version} · {host.host === "desktop" ? `Desktop for ${host.platform}` : `Web, ${host.platform}`}
          </p>
        </div>
      </div>
      {host.updates && <UpdateCheck updates={host.updates} />}
      <dl className="kv about-kv">
        {catalog && (
          <div>
            <dt>Data set</dt>
            <dd>
              {catalog.region.name} · {catalog.version}
            </dd>
          </div>
        )}
        <div>
          <dt>Map engine</dt>
          <dd>MapLibre GL JS {mapLibreVersion}</dd>
        </div>
        {Object.entries(host.details).map(([k, v]) => (
          <div key={k}>
            <dt>{k}</dt>
            <dd>{v}</dd>
          </div>
        ))}
      </dl>
      <p className="about-privacy">
        Solvor GIS collects no usage statistics. Problem reports are made only when you ask for one, and you decide whether to send it. With a connection, map tiles come from the basemap providers below, and searches beyond the installed data, places you look up, elevations, OpenStreetMap data requests, route stops and areas you count go to Photon (komoot), AWS (Terrain Tiles and the Copernicus DEM), the Overpass API, the FOSSGIS route server (Valhalla) and WorldPop.
      </p>
      {sources.length > 0 && (
        <details className="about-section">
          <summary>Map data sources ({sources.length})</summary>
          <ul className="about-list">
            {sources.map((s) => (
              <li key={`${s.provider}${s.licence}`}>
                <strong>{s.provider}</strong> · {s.licence}
                <span className="muted"> {s.attribution}</span>
              </li>
            ))}
          </ul>
        </details>
      )}
      <details className="about-section">
        <summary>Online basemaps</summary>
        <ul className="about-list">
          {[...new Map(PROVIDERS.map((p) => [p.by, p])).values()].map((p) => (
            <li key={p.by}>
              <strong>{p.by}</strong> · {p.terms}
              <span className="muted"> {p.attribution.replace(/<[^>]+>/g, "")}</span>
            </li>
          ))}
        </ul>
      </details>
      <details className="about-section">
        <summary>Open-source software ({native.length + WEB_NOTICES.length})</summary>
        <p className="muted">Solvor GIS is built with these open-source components.</p>
        <table className="about-table">
          <thead>
            <tr>
              <th>Component</th>
              <th>Version</th>
              <th>Licence</th>
            </tr>
          </thead>
          <tbody>
            {[...WEB_NOTICES, ...native].map(([n, v, l]) => (
              <tr key={n}>
                <td>{n}</td>
                <td>{v}</td>
                <td>{l}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </details>
    </Modal>
  );
}

function aboutText(host: ReturnType<typeof hostInfo>, dataSet?: string, dataVersion?: string): string {
  return [
    `${host.app} ${host.version}`,
    host.host === "desktop" ? `Desktop for ${host.platform}` : `Web, ${host.platform}`,
    ...Object.entries(host.details).map(([k, v]) => `${k}: ${v}`),
    `MapLibre GL JS ${mapLibreVersion}`,
    ...(dataSet ? [`Data set: ${dataSet} ${dataVersion ?? ""}`.trim()] : []),
  ].join("\n");
}

// ------------------------------------------------------------------ report a problem

function ReportDialog({ ws, context }: { ws: Workspace | null; context?: string }) {
  const [text, setText] = useState(context ?? "");
  const [details, setDetails] = useState(true);
  const [saved, setSaved] = useState<string | null>(null);
  const report = buildReport({ description: text, details, ws });
  const errors = errorLog().length;
  return (
    <Modal
      title="Report a problem"
      wide
      testid="report-dialog"
      footer={
        <>
          <span className="muted modal-note">{saved ?? "Nothing is sent automatically."}</span>
          <span className="modal-links">
            <button type="button" className="btn" data-testid="report-copy" onClick={() => void copyText(report, "Problem report")}>
              Copy report
            </button>
            <button
              type="button"
              className="btn primary"
              data-testid="report-save"
              onClick={() =>
                void saveReport(report)
                  .then((m) => {
                    setSaved(m);
                    notify(m, { tone: "success" });
                  })
                  .catch((e: unknown) => notify(`Could not save the report: ${e instanceof Error ? e.message : String(e)}`, { tone: "error" }))
              }
            >
              Save report file
            </button>
          </span>
        </>
      }
    >
      <p className="modal-lede">Describe what happened and what you expected. Copy the report or save it as a file, then send it to your Solvor GIS support contact.</p>
      <label className="field">
        What happened?
        <textarea rows={4} value={text} onChange={(e) => setText(e.target.value)} placeholder="For example: I clicked Export PDF in the print layout and nothing happened." data-testid="report-text" />
      </label>
      <label className="check">
        <input type="checkbox" checked={details} onChange={(e) => setDetails(e.target.checked)} data-testid="report-details" />
        Include technical details ({errors === 0 ? "no errors recorded" : `${errors} recent error${errors === 1 ? "" : "s"}`})
      </label>
      <details className="about-section">
        <summary>Preview the report</summary>
        <p className="muted">This is everything the report contains. It has no project names, places or coordinates, but error messages can name files you worked with.</p>
        <pre className="report-preview" data-testid="report-preview">{report}</pre>
      </details>
    </Modal>
  );
}
