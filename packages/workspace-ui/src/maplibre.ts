/** One-time MapLibre setup shared by every map in the app (workspace, viewer, proof). */
import { addProtocol, setWorkerUrl } from "maplibre-gl";
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url";
import { Protocol } from "pmtiles";
import { glyphRequest } from "./glyphs";

let done = false;

export function ensureMapLibre(): void {
  if (done) return;
  done = true;
  // MapLibre 6 loads its worker as a separate ES module; the bundler emits it and we pass the URL.
  setWorkerUrl(maplibreWorkerUrl);
  addProtocol("pmtiles", new Protocol({ metadata: false }).tile);
  addProtocol("sgisfont", async (params, abort) => ({ data: await glyphRequest(params.url, abort.signal) }));
}

/** Tiles kept per source beyond those on screen (MapLibre's default grows with the viewport):
 * bounded for the desktop memory budget (Phase 8). */
export const TILE_CACHE_TILES = 60;
