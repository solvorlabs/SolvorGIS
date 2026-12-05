import type { DataSetCatalog } from "@solvor/contracts";
import { Map as MlMap } from "maplibre-gl";
import { useEffect, useRef, useState } from "react";
import { ensureMapLibre } from "./maplibre";
import { type StartPalette, startStyle } from "./style";
import type { Transport } from "./transport";
import { useThemePref } from "./theme";

function palette(): StartPalette {
  const css = getComputedStyle(document.documentElement);
  const v = (k: string, d: string) => css.getPropertyValue(k).trim() || d;
  return {
    bg: v("--map-bg", "#e7ecef"),
    water: v("--map-water", "#c6d9e3"),
    green: v("--map-green", "#dce6dc"),
    road: v("--map-road", "#ffffff"),
    building: v("--map-building", "#d6dde2"),
    coverage: v("--map-coverage", "#0e6e73"),
  };
}

/** Effective dark/light state (the explicit choice, or the OS setting under "System"). */
function useDark(): boolean {
  const pref = useThemePref();
  const [os, setOs] = useState(() => typeof window !== "undefined" && !!window.matchMedia?.("(prefers-color-scheme: dark)").matches);
  useEffect(() => {
    const m = window.matchMedia?.("(prefers-color-scheme: dark)");
    if (!m) return;
    const on = () => setOs(m.matches);
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, []);
  return pref === "dark" || (pref === "system" && os);
}

export function StartMapCanvas({ catalog, transport }: { catalog: DataSetCatalog; transport: Transport }) {
  const el = useRef<HTMLDivElement>(null);
  const map = useRef<{ instance: MlMap; colors: StartPalette } | null>(null);
  const [ready, setReady] = useState(false);
  const dark = useDark();
  useEffect(() => {
    ensureMapLibre();
    const [w, s, e, n] = catalog.region.bbox as [number, number, number, number];
    const colors = palette();
    const m = new MlMap({
      container: el.current as HTMLDivElement,
      style: startStyle(catalog, transport, colors),
      bounds: [[w, s], [e, n]],
      fitBoundsOptions: { padding: { top: 48, bottom: 72, left: 56, right: 56 } },
      interactive: false,
      attributionControl: false,
      fadeDuration: 0,
    });
    map.current = { instance: m, colors };
    m.once("idle", () => setReady(true));
    // Tiles that never arrive (a missing data set) must not leave the area blank forever.
    const t = setTimeout(() => setReady(true), 2500);
    return () => {
      clearTimeout(t);
      m.remove();
      map.current = null;
    };
  }, [catalog, transport]);
  // Re-colour when the theme changes (after the new tokens have applied).
  useEffect(() => {
    const startMap = map.current;
    if (!startMap) return;
    const id = requestAnimationFrame(() => {
      const colors = palette();
      if (Object.entries(colors).every(([key, color]) => startMap.colors[key as keyof StartPalette] === color)) return;
      startMap.instance.setStyle(startStyle(catalog, transport, colors), { diff: true });
      startMap.colors = colors;
    });
    return () => cancelAnimationFrame(id);
  }, [dark, catalog, transport]);
  return <div ref={el} className={`start-map-canvas ${ready ? "ready" : ""}`} data-testid="start-map" />;
}
