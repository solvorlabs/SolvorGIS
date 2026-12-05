/**
 * The start screen shell: a panel (brand, actions, recent work, data status) beside a quiet map
 * of the installed region with its coverage outlined. Shared by the project picker and the
 * hosted sign-in page.
 */
import type { DataSetCatalog } from "@solvor/contracts";
import { Component, lazy, type ReactNode, Suspense } from "react";
import { ThemeSelect } from "./theme";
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

const StartMapCanvas = lazy(async () => ({ default: (await import("./StartMapCanvas")).StartMapCanvas }));

/** The background map is decoration: if it cannot load, show the empty canvas, not an error. */
class QuietMapBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  override state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  override render() {
    return this.state.failed ? <div className="start-map-canvas" /> : this.props.children;
  }
}

function StartMap({ catalog, transport }: { catalog: DataSetCatalog; transport: Transport }) {
  const attribution = Object.values(catalog.sources)
    .map((s) => s.attribution)
    .find((a) => a && /OpenStreetMap/.test(a));
  return (
    <div className="start-map" aria-hidden="true">
      <QuietMapBoundary>
        <Suspense fallback={<div className="start-map-canvas" />}>
          <StartMapCanvas catalog={catalog} transport={transport} />
        </Suspense>
      </QuietMapBoundary>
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
