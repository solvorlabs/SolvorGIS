/**
 * Print layout editor (Phase 7). Pages are physical (mm); the map frame is the page minus its
 * margins and is set by a centre, a scale (1:n) and a bearing. Elements are placed by an offset
 * from a page corner, so they keep their place when the page size or orientation changes. The
 * preview is rendered by the host from the same scene the exports use.
 */
import type { LayoutElement, PrintLayout, ProjectDocument } from "@solvor/contracts";
import { useEffect, useRef, useState } from "react";
import { scaleForZoom } from "../cartography";
import { type LayoutPreview, type MapExportFormat, errorText } from "../data";
import { localId } from "../project";
import { renderPrintBasemap } from "../printBasemap";
import { type Workspace, useWs } from "../store";

const PAGES = { A4: [210, 297], A3: [297, 420] } as const;
const SCALES = [500, 1000, 2000, 2500, 5000, 10000, 25000, 50000, 100000, 250000, 500000, 1000000];
const EL_LABEL: Record<LayoutElement["type"], string> = {
  title: "Title",
  text: "Text",
  legend: "Legend",
  northArrow: "North arrow",
  scaleBar: "Scale bar",
  attribution: "Attribution",
  annotation: "Annotation (with leader to a point)",
};
const FORMATS: Array<{ f: MapExportFormat; label: string; raster: boolean }> = [
  { f: "pdf", label: "PDF (vector)", raster: false },
  { f: "svg", label: "SVG (vector)", raster: false },
  { f: "png", label: "PNG", raster: true },
  { f: "jpeg", label: "JPEG", raster: true },
  { f: "geotiff", label: "GeoTIFF (map frame, georeferenced)", raster: true },
];

/** A round scale near the map's current one. */
function niceScale(s: number): number {
  const m = 10 ** Math.floor(Math.log10(s));
  const n = [1, 2, 2.5, 5, 10].find((x) => x * m >= s * 0.9) ?? 10;
  return Math.max(100, Math.round(n * m));
}

function layoutsOf(doc: ProjectDocument): PrintLayout[] {
  return (doc.layouts ?? []) as PrintLayout[];
}

export function defaultLayout(ws: Workspace): PrintLayout {
  const s = ws.getState();
  const b = s.mapApi?.bounds();
  const center: [number, number] = b ? [(b[0] + b[2]) / 2, (b[1] + b[3]) / 2] : [s.doc.views[0]?.center[0] ?? 0, s.doc.views[0]?.center[1] ?? 0];
  return {
    id: localId("layout"),
    name: `${s.doc.name} – A4`,
    page: { preset: "A4", orientation: "landscape", widthMm: 297, heightMm: 210 },
    map: { center: [Number(center[0].toFixed(6)), Number(center[1].toFixed(6))], scale: niceScale(scaleForZoom(s.zoom, center[1])), bearing: Math.round(s.bearing * 10) / 10, margins: [22, 10, 16, 10] },
    elements: [
      { id: localId("el"), type: "title", anchor: "topLeft", xMm: 10, yMm: 6, wMm: 200, hMm: 12, text: s.doc.name, sizePt: 18 },
      { id: localId("el"), type: "legend", anchor: "topRight", xMm: 14, yMm: 26, wMm: 60, hMm: 60, sizePt: 8 },
      { id: localId("el"), type: "northArrow", anchor: "topRight", xMm: 14, yMm: 90, wMm: 12, hMm: 18 },
      { id: localId("el"), type: "scaleBar", anchor: "bottomLeft", xMm: 14, yMm: 20, wMm: 60, hMm: 8, units: s.doc.coordinatePreferences?.distanceUnits ?? "metric" },
      { id: localId("el"), type: "attribution", anchor: "bottomLeft", xMm: 10, yMm: 4, wMm: 277, hMm: 8, sizePt: 7 },
    ],
  };
}

function saveLayouts(ws: Workspace, fn: (ls: PrintLayout[]) => PrintLayout[]) {
  ws.getState().update((d) => ({ ...d, layouts: fn(layoutsOf(d)) as ProjectDocument["layouts"] }));
}

export function PrintPanel({ ws }: { ws: Workspace }) {
  const doc = useWs(ws, (s) => s.doc);
  const basemapMode = useWs(ws, (s) => s.basemapStatus?.plan.mode);
  const api = useWs(ws, (s) => s.transport.data?.cartography);
  const projectId = useWs(ws, (s) => s.projectId);
  const layouts = layoutsOf(doc);
  const [selected, setSelected] = useState<string | null>(layouts[0]?.id ?? null);
  const layout = layouts.find((l) => l.id === selected) ?? layouts[0];
  const [preview, setPreview] = useState<LayoutPreview | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const [dpi, setDpi] = useState(150);
  const [quality, setQuality] = useState(90);
  const [transparent, setTransparent] = useState(false);
  const seq = useRef(0);

  const set = (fn: (l: PrintLayout) => PrintLayout) => layout && saveLayouts(ws, (ls) => ls.map((x) => (x.id === layout.id ? fn(x) : x)));
  const setEl = (id: string, patch: Partial<LayoutElement>) => set((l) => ({ ...l, elements: l.elements.map((e) => (e.id === id ? { ...e, ...patch } : e)) }));

  // Preview from the same scene as the exports (debounced; the unsaved document is sent).
  const baseKey = useWs(ws, (s) => s.basemapStatus?.key ?? "");
  const baseReady = useWs(ws, (s) => s.baseStyle !== null);
  const docKey = layout ? JSON.stringify([layout, doc.layerTree, doc.basemap, baseKey, baseReady]) : "";
  useEffect(() => {
    if (!api || !layout) return;
    const n = ++seq.current;
    const t = setTimeout(() => {
      setPreviewError(null);
      renderPrintBasemap(ws, layout, 60)
        .catch(() => null)
        .then((bm) => api.preview(projectId, layout.id, 60, ws.getState().doc, bm))
        .then((p) => n === seq.current && setPreview(p))
        .catch((e: unknown) => n === seq.current && setPreviewError(errorText(e)));
    }, 500);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [docKey, api, projectId]);

  if (!api) {
    return (
      <section className="panel print-panel" aria-label="Print layout">
        <header className="panel-head">
          <h2>Print layout</h2>
        </header>
        <p className="muted">Print and export need the Solvor GIS desktop app or the hosted workspace.</p>
      </section>
    );
  }

  const exportAs = async (format: MapExportFormat) => {
    if (!layout) return;
    setBusy(format);
    setResult(null);
    try {
      const bm = await renderPrintBasemap(ws, layout, Math.min(300, Math.max(72, dpi))).catch(() => null);
      const r = await api.exportLayout(projectId, layout.id, { format, dpi, quality, transparent }, ws.getState().doc, bm);
      const size = r.width && r.height ? ` · ${r.width} × ${r.height} px` : "";
      setResult(`${r.message}${size}`);
      ws.getState().announce(`${format.toUpperCase()} export finished. ${r.message}`);
    } catch (e) {
      setResult(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const pagePreset = (preset: PrintLayout["page"]["preset"], orientation: PrintLayout["page"]["orientation"]) =>
    set((l) => {
      if (preset === "custom") return { ...l, page: { ...l.page, preset, orientation } };
      const [a, b] = PAGES[preset];
      const [w, h] = orientation === "landscape" ? [b, a] : [a, b];
      return { ...l, page: { ...l.page, preset, orientation, widthMm: w, heightMm: h } };
    });

  const rotatedGeotiff = layout ? Math.abs((layout.map.bearing ?? 0) % 360) > 1e-6 : false;
  const pxW = layout ? Math.round((layout.page.widthMm / 25.4) * dpi) : 0;
  const pxH = layout ? Math.round((layout.page.heightMm / 25.4) * dpi) : 0;
  const tooBig = Math.max(pxW, pxH) > 20000 || (pxW * pxH) / 1e6 > 250;

  return (
    <section className="panel print-panel" aria-label="Print layout">
      <header className="panel-head">
        <h2>Print layout</h2>
        <button data-tip="Close" type="button" className="icon-btn panel-close" aria-label="Close print layout" onClick={() => ws.getState().openPanel(null)}>
          ×
        </button>
      </header>
      <div className="export-row">
        {layouts.length > 0 && (
          <select value={layout?.id} onChange={(e) => setSelected(e.target.value)} aria-label="Layout" data-testid="layout-select">
            {layouts.map((l) => (
              <option key={l.id} value={l.id}>
                {l.name}
              </option>
            ))}
          </select>
        )}
        <button data-tip="New page from the current view"
          type="button"
          className="btn"
          data-testid="new-layout"
          onClick={() => {
            const l = defaultLayout(ws);
            saveLayouts(ws, (ls) => [...ls, l]);
            setSelected(l.id);
            ws.getState().announce("New A4 layout from the current map view.");
          }}
        >
          New layout from map
        </button>
        {layout && (
          <button data-tip="Delete this layout"
            type="button"
            className="link-btn"
            onClick={() => {
              saveLayouts(ws, (ls) => ls.filter((x) => x.id !== layout.id));
              setSelected(null);
              setPreview(null);
            }}
          >
            Delete
          </button>
        )}
      </div>
      {doc.basemap !== "none" && basemapMode && basemapMode !== "installed" && (
        <p className="muted" data-testid="print-basemap-note">
          The basemap is printed as an image at the export resolution (up to 4,096 pixels per side), with its attribution. Your layers stay sharp vectors in PDF and SVG.
        </p>
      )}
      {!layout && <p className="muted">A layout puts the map on a page with a title, legend, north arrow, scale bar and attribution, for PDF, SVG, PNG, JPEG or GeoTIFF export.</p>}
      {layout && (
        <>
          <label className="field">
            Name
            <input value={layout.name} onChange={(e) => e.target.value.trim() && set((l) => ({ ...l, name: e.target.value.slice(0, 200) }))} />
          </label>
          <fieldset>
            <legend>Page</legend>
            <div className="row2">
              <label className="field">
                Size
                <select value={layout.page.preset} onChange={(e) => pagePreset(e.target.value as PrintLayout["page"]["preset"], layout.page.orientation)} data-testid="page-preset">
                  <option value="A4">A4</option>
                  <option value="A3">A3</option>
                  <option value="custom">Custom</option>
                </select>
              </label>
              <label className="field">
                Orientation
                <select value={layout.page.orientation} onChange={(e) => pagePreset(layout.page.preset, e.target.value as PrintLayout["page"]["orientation"])} data-testid="page-orientation">
                  <option value="landscape">Landscape</option>
                  <option value="portrait">Portrait</option>
                </select>
              </label>
            </div>
            <div className="row2">
              <label className="field">
                Width mm
                <input type="number" min={50} max={2000} value={layout.page.widthMm} disabled={layout.page.preset !== "custom"} onChange={(e) => set((l) => ({ ...l, page: { ...l.page, widthMm: Math.max(50, Math.min(2000, Number(e.target.value) || 50)) } }))} data-testid="page-width" />
              </label>
              <label className="field">
                Height mm
                <input type="number" min={50} max={2000} value={layout.page.heightMm} disabled={layout.page.preset !== "custom"} onChange={(e) => set((l) => ({ ...l, page: { ...l.page, heightMm: Math.max(50, Math.min(2000, Number(e.target.value) || 50)) } }))} data-testid="page-height" />
              </label>
            </div>
            <p className="muted">Elements keep their distance from their page corner when the size changes.</p>
          </fieldset>
          <fieldset>
            <legend>Map frame</legend>
            <div className="row2">
              <label className="field">
                Scale 1:
                <input type="number" min={100} max={100000000} list="print-scales" value={layout.map.scale} onChange={(e) => set((l) => ({ ...l, map: { ...l.map, scale: Math.max(100, Number(e.target.value) || 100) } }))} data-testid="map-scale" />
                <datalist id="print-scales">
                  {SCALES.map((s) => (
                    <option key={s} value={s} />
                  ))}
                </datalist>
              </label>
              <label className="field">
                Bearing °
                <input type="number" min={-360} max={360} value={layout.map.bearing ?? 0} onChange={(e) => set((l) => ({ ...l, map: { ...l.map, bearing: Math.max(-360, Math.min(360, Number(e.target.value) || 0)) } }))} />
              </label>
            </div>
            <div className="row2">
              <label className="field">
                Centre longitude
                <input type="number" step={0.0001} value={layout.map.center[0]} onChange={(e) => set((l) => ({ ...l, map: { ...l.map, center: [Number(e.target.value), l.map.center[1] ?? 0] } }))} />
              </label>
              <label className="field">
                Centre latitude
                <input type="number" step={0.0001} value={layout.map.center[1]} onChange={(e) => set((l) => ({ ...l, map: { ...l.map, center: [l.map.center[0] ?? 0, Number(e.target.value)] } }))} />
              </label>
            </div>
            <label className="field">
              Margins mm (top, right, bottom, left)
              <input
                defaultValue={layout.map.margins.join(", ")}
                key={layout.id}
                onBlur={(e) => {
                  const m = e.target.value.split(",").map((x) => Math.max(0, Number(x.trim()) || 0));
                  if (m.length === 4) set((l) => ({ ...l, map: { ...l.map, margins: m as [number, number, number, number] } }));
                }}
              />
            </label>
            <button data-tip="Match the frame to the map"
              type="button"
              className="btn"
              data-testid="use-map-view"
              onClick={() => {
                const s = ws.getState();
                const b = s.mapApi?.bounds();
                if (!b) return;
                const c: [number, number] = [Number(((b[0] + b[2]) / 2).toFixed(6)), Number(((b[1] + b[3]) / 2).toFixed(6))];
                set((l) => ({ ...l, map: { ...l.map, center: c, scale: niceScale(scaleForZoom(s.zoom, c[1])), bearing: Math.round(s.bearing * 10) / 10 } }));
              }}
            >
              Use the current map view
            </button>
          </fieldset>
          <fieldset>
            <legend>Elements</legend>
            {layout.elements.map((el) => (
              <div key={el.id} className="el-card" data-testid={`element-${el.type}`}>
                <div className="widget-head">
                  <strong>{EL_LABEL[el.type]}</strong>
                  <button data-tip="Remove this element" type="button" className="link-btn" onClick={() => set((l) => ({ ...l, elements: l.elements.filter((e) => e.id !== el.id) }))}>
                    Remove
                  </button>
                </div>
                {(el.type === "title" || el.type === "text" || el.type === "annotation" || el.type === "attribution") && (
                  <label className="field">
                    {el.type === "attribution" ? "Extra text (sources are added automatically)" : "Text"}
                    <input value={el.text ?? ""} onChange={(e) => setEl(el.id, { text: e.target.value.slice(0, 2000) })} />
                  </label>
                )}
                <label className="field">
                  Anchored to
                  <select value={el.anchor} onChange={(e) => setEl(el.id, { anchor: e.target.value as LayoutElement["anchor"] })}>
                    <option value="topLeft">Top left</option>
                    <option value="topRight">Top right</option>
                    <option value="bottomLeft">Bottom left</option>
                    <option value="bottomRight">Bottom right</option>
                  </select>
                </label>
                <div className="el-row">
                  {(["xMm", "yMm", "wMm", "hMm"] as const).map((k) => (
                    <label key={k} className="field">
                      {{ xMm: "From side mm", yMm: "From edge mm", wMm: "Width mm", hMm: "Height mm" }[k]}
                      <input type="number" min={k === "wMm" || k === "hMm" ? 1 : undefined} value={el[k]} onChange={(e) => setEl(el.id, { [k]: Math.max(k === "wMm" || k === "hMm" ? 1 : -1000, Number(e.target.value) || 0) })} />
                    </label>
                  ))}
                </div>
                {el.type === "annotation" && (
                  <div className="row2">
                    <label className="field">
                      Points at longitude
                      <input type="number" step={0.0001} value={el.lon ?? layout.map.center[0]} onChange={(e) => setEl(el.id, { lon: Number(e.target.value) })} />
                    </label>
                    <label className="field">
                      latitude
                      <input type="number" step={0.0001} value={el.lat ?? layout.map.center[1]} onChange={(e) => setEl(el.id, { lat: Number(e.target.value) })} />
                    </label>
                  </div>
                )}
                {el.type === "scaleBar" && (
                  <label className="field">
                    Units
                    <select value={el.units ?? "metric"} onChange={(e) => setEl(el.id, { units: e.target.value as "metric" | "imperial" })}>
                      <option value="metric">Metric</option>
                      <option value="imperial">Imperial</option>
                    </select>
                  </label>
                )}
                {el.type !== "northArrow" && el.type !== "scaleBar" && (
                  <label className="field">
                    Text size pt
                    <input type="number" min={4} max={96} value={el.sizePt ?? 9} onChange={(e) => setEl(el.id, { sizePt: Math.max(4, Math.min(96, Number(e.target.value) || 9)) })} />
                  </label>
                )}
              </div>
            ))}
            <label className="field">
              Add element
              <select
                value=""
                data-testid="add-element"
                onChange={(e) => {
                  const type = e.target.value as LayoutElement["type"];
                  if (!type) return;
                  const el: LayoutElement = {
                    id: localId("el"),
                    type,
                    anchor: "topLeft",
                    xMm: 20,
                    yMm: 30,
                    wMm: type === "northArrow" ? 12 : 60,
                    hMm: type === "northArrow" ? 18 : type === "legend" ? 50 : 10,
                    ...(type === "annotation" ? { text: "Note", lon: layout.map.center[0], lat: layout.map.center[1], sizePt: 9 } : type === "text" || type === "title" ? { text: type === "title" ? doc.name : "Text", sizePt: type === "title" ? 18 : 9 } : {}),
                  };
                  set((l) => ({ ...l, elements: [...l.elements, el] }));
                }}
              >
                <option value="">Choose…</option>
                {(Object.keys(EL_LABEL) as LayoutElement["type"][]).map((t) => (
                  <option key={t} value={t}>
                    {EL_LABEL[t]}
                  </option>
                ))}
              </select>
            </label>
          </fieldset>
          <fieldset>
            <legend>Preview</legend>
            {preview ? (
              <img className="print-preview" src={preview.dataUrl} alt={`Preview of ${layout.name}: ${preview.info.layers.join(", ") || "basemap only"}, 1:${Math.round(preview.info.scale).toLocaleString("en-US")}`} data-testid="print-preview" data-digest={preview.digest} />
            ) : (
              <p className="muted">{previewError ?? "Rendering preview…"}</p>
            )}
            {preview && (
              <p className="muted" data-testid="preview-report">
                {preview.report.labelsPlaced} labels placed{preview.report.labelsSkipped ? `, ${preview.report.labelsSkipped} left out where they would overlap` : ""}
                {preview.report.scaleBar ? ` · scale bar ${preview.report.scaleBar}` : ""}
                {preview.report.legendTruncated ? " · legend too long for its box (enlarge it)" : ""}
              </p>
            )}
            {preview?.info.warnings.map((w) => (
              <p key={w} className="warning">
                {w}
              </p>
            ))}
            {previewError && preview && <p className="warning">{previewError}</p>}
          </fieldset>
          <fieldset>
            <legend>Export</legend>
            <div className="row3">
              <label className="field">
                Raster DPI
                <input type="number" min={72} max={600} value={dpi} onChange={(e) => setDpi(Math.max(72, Math.min(600, Number(e.target.value) || 150)))} data-testid="export-dpi" />
              </label>
              <label className="field">
                JPEG quality
                <input type="number" min={1} max={100} value={quality} onChange={(e) => setQuality(Math.max(1, Math.min(100, Number(e.target.value) || 90)))} />
              </label>
              <label className="check">
                <input type="checkbox" checked={transparent} onChange={(e) => setTransparent(e.target.checked)} />
                Transparent (PNG, GeoTIFF)
              </label>
            </div>
            <p className="muted">
              Raster size at {dpi} dpi: {pxW.toLocaleString()} × {pxH.toLocaleString()} px{tooBig ? " — above the limit (20,000 px a side, 250 megapixels); lower the DPI." : "."}
            </p>
            <div className="export-row">
              {FORMATS.map((x) => (
                <button data-tip={x.f === "geotiff" && rotatedGeotiff ? "Needs a north-up frame (bearing 0)" : `Save the layout as ${x.label.split(" (")[0]}`}
                  key={x.f}
                  type="button"
                  className="btn"
                  data-testid={`export-${x.f}`}
                  disabled={busy !== null || (x.raster && tooBig) || (x.f === "geotiff" && rotatedGeotiff)}
                  title={x.f === "geotiff" && rotatedGeotiff ? "A GeoTIFF needs a north-up frame: set the bearing to 0" : undefined}
                  onClick={() => void exportAs(x.f)}
                >
                  {busy === x.f ? "Exporting…" : x.label}
                </button>
              ))}
            </div>
            {result && (
              <p className="service-message" role="status" data-testid="export-result">
                {result}
              </p>
            )}
          </fieldset>
        </>
      )}
    </section>
  );
}
