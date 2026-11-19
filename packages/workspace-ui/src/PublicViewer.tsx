import type { DataSetCatalog, PublicMap } from "@solvor/contracts";
import { VIEWER_VERSION } from "@solvor/contracts/constants";
import { useEffect, useMemo } from "react";
import "maplibre-gl/dist/maplibre-gl.css";
import { LiveRegion, MapTools, ModeChip, StatusBar } from "./components/Chrome";
import { BasemapGallery, LayersPanel } from "./components/LayersPanel";
import { MapView } from "./components/MapView";
import { createWorkspace, useWs } from "./store";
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
    return <ViewerMessage title="Update needed" text="This map was published with a newer version of Solvor. Reload the page to get the latest viewer." />;
  }
  return (
    <div className={`workspace viewer ${layersOpen ? "layers-open" : ""}`}>
      <header className="topbar">
        <h1 className="viewer-title">{map.title}</h1>
        <span className="muted viewer-meta">Published {new Date(map.publishedAt).toLocaleDateString()} · read-only</span>
        <button type="button" className={`nav-btn ${layersOpen ? "active" : ""}`} aria-pressed={layersOpen} onClick={() => ws.setState({ layersOpen: !layersOpen })}>
          Layers
        </button>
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
