/** One-time MapLibre setup shared by every map in the app (workspace, viewer, proof). */
import { addProtocol, type Map as MlMap, setWorkerUrl } from "maplibre-gl";
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url";
import { PMTiles, Protocol } from "pmtiles";
import { glyphRequest } from "./glyphs";
import { spriteRequest } from "./mapAssetBatch";
import { TileRangeSource } from "./tileRanges";

let done = false;

export function ensureMapLibre(): void {
  if (done) return;
  done = true;
  // MapLibre 6 loads its worker as a separate ES module; the bundler emits it and we pass the URL.
  setWorkerUrl(maplibreWorkerUrl);
  const archives = new Protocol({ metadata: false });
  addProtocol("pmtiles", (params, abort) => {
    if (params.type === "json") {
      const url = params.url.slice("pmtiles://".length);
      const prefix = `${window.location.origin}/data/`;
      // This route serves immutable, versioned catalog files. Custom archives keep the usual reader.
      if (url.startsWith(prefix) && /^[^/]+\/[^/]+\/.+\.pmtiles$/.test(url.slice(prefix.length)) && !archives.get(url)) {
        archives.add(new PMTiles(new TileRangeSource(url)));
      }
    }
    return archives.tile(params, abort);
  });
  addProtocol("sgisfont", async (params, abort) => ({ data: await glyphRequest(params.url, abort.signal) }));
  addProtocol("sgissprite", async (params, abort) => ({ data: await spriteRequest(params.url, abort.signal, params.type === "json") }));
}

/** Tiles kept per source beyond those on screen (MapLibre's default grows with the viewport):
 * bounded for the desktop memory budget. */
export const TILE_CACHE_TILES = 60;

export function attachTerrainCacheCleanup(map: MlMap): () => void {
  let hadTerrain = map.getTerrain() !== null;

  const trim = () => {
    if (map.getTerrain() || !map.style) return;
    // Terrain covers several zoom levels. Once the flat map has settled, retain its visible
    // tiles and the same-zoom cache used for panning. These caches belong to MapLibre.
    for (const manager of Object.values(map.style.tileManagers)) {
      const zooms = new Set(manager.getRenderableIds().map((id) => manager.getTileByID(id)?.tileID.overscaledZ));
      manager._outOfViewCache.filter((tile) => zooms.has(tile.tileID.overscaledZ));
    }
    // Tile eviction can return raster textures to the renderer's reuse pool.
    for (const textures of Object.values(map.painter._tileTextures)) {
      for (const texture of textures) texture.destroy();
      textures.length = 0;
    }
    // Submit the deletes even if the settled map has no further frames to draw.
    map.painter.context.gl.flush();
  };

  const onTerrain = () => {
    const hasTerrain = map.getTerrain() !== null;
    if (hasTerrain === hadTerrain) return;
    hadTerrain = hasTerrain;
    map.off("idle", trim);
    if (!hasTerrain) map.once("idle", trim);
  };

  map.on("terrain", onTerrain);
  return () => {
    map.off("terrain", onTerrain);
    map.off("idle", trim);
  };
}
