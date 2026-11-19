import type { StyleSpecification } from "maplibre-gl";
import type { ProofScenario, Transport } from "../transport";

/** Resolve a scenario source to a URL the webview may load under the transport's rules. */
export function resolveSource(t: Transport, source: string): string {
  if (source.startsWith("pack:")) return t.resourceUrl(`pack/${source.slice(5)}`);
  if (t.offline) throw new Error(`offline transport refused network source ${source}`);
  if (!source.startsWith("https://")) throw new Error(`unsupported source ${source}`);
  return source;
}

const ATTR_OSM = '© <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors, Protomaps';
const ATTR_S2 = "Contains modified Copernicus Sentinel data 2025";
const ATTR_DEM = "Copernicus DEM GLO-30 © DLR e.V., © Airbus DS, provided under COPERNICUS by the EU and ESA";

/** Basemap from a Protomaps-schema PMTiles archive plus native-rendered raster layers. */
export function proofStyle(t: Transport, s: ProofScenario, imagery: string | null): StyleSpecification {
  const pm = `pmtiles://${resolveSource(t, s.pmtiles)}`;
  const tiles = (layer: string) => [t.resourceUrl(`tiles/${layer}/{z}/{x}/{y}.png`)];
  const style: StyleSpecification = {
    version: 8,
    sources: {
      basemap: { type: "vector", url: pm, attribution: ATTR_OSM },
      dem: { type: "raster-dem", tiles: tiles("dem"), tileSize: 256, encoding: "mapbox", maxzoom: 14, attribution: ATTR_DEM },
    },
    layers: [
      { id: "background", type: "background", paint: { "background-color": "#e8e4dc" } },
      { id: "earth", type: "fill", source: "basemap", "source-layer": "earth", paint: { "fill-color": "#efece4" } },
      { id: "landuse", type: "fill", source: "basemap", "source-layer": "landuse", paint: { "fill-color": "#d9e7c9", "fill-opacity": 0.7 } },
      { id: "water", type: "fill", source: "basemap", "source-layer": "water", paint: { "fill-color": "#a8c8e4" } },
      { id: "roads", type: "line", source: "basemap", "source-layer": "roads", paint: { "line-color": "#ffffff", "line-width": ["interpolate", ["linear"], ["zoom"], 12, 0.5, 17, 6] } },
      { id: "buildings", type: "fill", source: "basemap", "source-layer": "buildings", paint: { "fill-color": "#d6cfc4" } },
    ],
  };
  if (imagery) {
    style.sources[imagery] = { type: "raster", tiles: tiles(imagery), tileSize: 256, maxzoom: 16, attribution: ATTR_S2 };
    style.layers.splice(1, 0, { id: "imagery", type: "raster", source: imagery, paint: { "raster-opacity": 1 } });
    // Keep only roads above imagery so the comparison stays readable.
    style.layers = style.layers.filter((l) => !["earth", "landuse", "buildings"].includes(l.id));
  }
  return style;
}

export const buildingExtrusionLayer = {
  id: "buildings-3d",
  type: "fill-extrusion" as const,
  source: "basemap",
  "source-layer": "buildings",
  minzoom: 14,
  paint: {
    "fill-extrusion-color": "#c9b8a3",
    "fill-extrusion-height": ["coalesce", ["get", "height"], 6] as unknown as number,
    "fill-extrusion-opacity": 0.9,
  },
};
