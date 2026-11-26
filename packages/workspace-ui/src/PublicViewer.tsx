import type { DataSetCatalog, PublicMap } from "@solvor/contracts";
import { VIEWER_VERSION } from "@solvor/contracts/constants";
import { useEffect, useMemo, useState } from "react";
import "maplibre-gl/dist/maplibre-gl.css";
import { LiveRegion, MapTools, ModeChip, StatusBar } from "./components/Chrome";
import { BasemapGallery, LayersPanel } from "./components/LayersPanel";
import { MapView } from "./components/MapView";
import { createWorkspace, useWs } from "./store";
import { attachBasemaps } from "./basemapLoader";
import { projectLegend } from "./handoff";
import { LegendView } from "./components/Symbology";
import { ThemeSelect } from "./theme";
import type { Transport } from "./transport";

/**
 * Read-only public map. Viewers can pan, inspect, toggle layers and measure locally; nothing is
 * saved and no account is needed. Identify uses only the public tile attributes.
 */
export function PublicViewer({ map, catalog, transport }: { map: PublicMap; catalog: DataSetCatalog; transport: Transport }) {
  const ws = useMemo(
    () => createWorkspace({ transport, catalog, projectId: "public", revision: map.revision, doc: map.document as never, readOnly: true }),
    [map, catalog, transport],
  );
  const layersOpen = useWs(ws, (s) => s.layersOpen);
  const doc = useWs(ws, (s) => s.doc);
  const [legendOpen, setLegendOpen] = useState(() => typeof window === "undefined" || window.innerWidth >= 768);
  const legend = projectLegend({ doc, catalog, datasets: {} });
  useEffect(() => attachBasemaps(ws), [ws]);
  useEffect(() => {
    if (window.innerWidth < 768) ws.setState({ layersOpen: false });
    document.title = `${map.title} — Solvor GIS`;
  }, [ws, map.title]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && ws.getState().escape()) e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [ws]);
  if (map.viewerVersion > VIEWER_VERSION) {
    return <ViewerMessage title="Update needed" text="This map was published with a newer version of Solvor GIS. Reload the page to get the latest viewer." />;
  }
  return (
    <div className={`workspace viewer ${layersOpen ? "layers-open" : ""}`}>
      <header className="topbar">
        <h1 className="viewer-title">{map.title}</h1>
        <span className="muted viewer-meta">Published {new Date(map.publishedAt).toLocaleDateString()} · read-only</span>
        <button data-tip="Show or hide the layer list" type="button" className={`nav-btn ${layersOpen ? "active" : ""}`} aria-pressed={layersOpen} onClick={() => ws.setState({ layersOpen: !layersOpen })}>
          Layers
        </button>
        <ThemeSelect />
        {legend.length > 0 && (
          <button data-tip="Show or hide the legend" type="button" className={`nav-btn ${legendOpen ? "active" : ""}`} aria-pressed={legendOpen} onClick={() => setLegendOpen(!legendOpen)} data-testid="viewer-legend-toggle">
            Legend
          </button>
        )}
      </header>
      <main className="stage" aria-label="Public map">
        {layersOpen && (
          <div className="side left">
            {map.document.layerTree.length ? <LayersPanel ws={ws} /> : <section className="panel"><BasemapGallery ws={ws} /></section>}
          </div>
        )}
        <div className="map-area">
          <MapView ws={ws} label={map.title} />
          <MapTools ws={ws} />
          <ModeChip ws={ws} />
          <StatusBar ws={ws} />
          {legendOpen && legend.length > 0 && (
            <aside className="viewer-legend" aria-label="Legend" data-testid="viewer-legend">
              {legend.map((g) => (
                <div key={g.layerId}>
                  <strong>{g.name}</strong>
                  <LegendView entries={g.entries} />
                </div>
              ))}
            </aside>
          )}
        </div>
      </main>
      <footer className="viewer-attribution">{map.attribution.join(" · ")}</footer>
      <LiveRegion ws={ws} />
    </div>
  );
}

export function ViewerMessage({ title, text }: { title: string; text: string }) {
  return (
    <main className="picker">
      <div className="picker-card" role="alert">
        <h1>{title}</h1>
        <p>{text}</p>
      </div>
    </main>
  );
}
