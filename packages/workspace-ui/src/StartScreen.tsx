/**
 * The start screen shell: a panel (brand, actions, recent work, data status) beside a quiet map
 * of the installed region with its coverage outlined. Shared by the project picker and the
 * hosted sign-in page.
 */
import type { DataSetCatalog } from "@solvor/contracts";
import { Map as MlMap } from "maplibre-gl";
import { useEffect, useRef, useState } from "react";
import { ensureMapLibre } from "./maplibre";
import { type StartPalette, startStyle } from "./style";
import { ThemeSelect, useThemePref } from "./theme";
import type { Transport } from "./transport";

/** The Solvor mark: the contour rings of the app icon. */
export function BrandMark({ size = 28 }: { size?: number }) {
  return (
    <svg className="brand-mark" width={size} height={size} viewBox="0 0 32 32" aria-hidden="true">
      <circle cx="16" cy="16" r="15" fill="var(--accent)" />
      <g fill="none" stroke="var(--brand-ring)" strokeWidth="1.6">
        <circle cx="16" cy="16" r="11" />
        <circle cx="16" cy="16" r="7" />
        <circle cx="16" cy="16" r="3" />
      </g>
    </svg>
  );
}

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

function StartMap({ catalog, transport }: { catalog: DataSetCatalog; transport: Transport }) {
  const el = useRef<HTMLDivElement>(null);
  const map = useRef<MlMap | null>(null);
  const [ready, setReady] = useState(false);
  const dark = useDark();
  useEffect(() => {
    ensureMapLibre();
    const [w, s, e, n] = catalog.region.bbox as [number, number, number, number];
    const m = new MlMap({
      container: el.current as HTMLDivElement,
      style: startStyle(catalog, transport, palette()),
      bounds: [[w, s], [e, n]],
      fitBoundsOptions: { padding: { top: 48, bottom: 72, left: 56, right: 56 } },
      interactive: false,
      attributionControl: false,
      fadeDuration: 0,
    });
    map.current = m;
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
    const m = map.current;
    if (!m) return;
    const id = requestAnimationFrame(() => m.setStyle(startStyle(catalog, transport, palette()), { diff: true }));
    return () => cancelAnimationFrame(id);
  }, [dark, catalog, transport]);
  const attribution = Object.values(catalog.sources)
    .map((s) => s.attribution)
    .find((a) => a && /OpenStreetMap/.test(a));
  return (
    <div className="start-map" aria-hidden="true">
      <div ref={el} className={`start-map-canvas ${ready ? "ready" : ""}`} data-testid="start-map" />
      <div className="start-map-caption">
        <span className="start-coverage-key">
          <svg width="22" height="8" viewBox="0 0 22 8">
            <line x1="0" y1="4" x2="22" y2="4" stroke="var(--map-coverage)" strokeWidth="1.5" strokeDasharray="3 3" />
          </svg>
          Area covered by the installed data
        </span>
        {attribution && <span className="start-attribution">{attribution.replace(/<[^>]+>/g, "")}</span>}
      </div>
    </div>
  );
}

export function StartShell({
  catalog,
  transport,
  children,
  footer,
  label,
}: {
  catalog: DataSetCatalog;
  transport: Transport;
  children: React.ReactNode;
  footer?: React.ReactNode;
  label: string;
}) {
  return (
    <main className="start" aria-label={label}>
      <section className="start-panel">
        <header className="start-brand">
          <BrandMark />
          <span className="start-wordmark">Solvor GIS</span>
          <ThemeSelect />
        </header>
        <div className="start-body">{children}</div>
        {footer && <footer className="start-foot">{footer}</footer>}
      </section>
      <StartMap catalog={catalog} transport={transport} />
    </main>
  );
}

export { relativeTime } from "./relative";
