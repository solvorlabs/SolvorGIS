/**
 * Product tour: a short spotlight walk through the workspace. It starts by itself once each time
 * the app starts (when a project opens and the map is ready), unless the person ticked "Don't
 * show the tour when Solvor GIS starts" (kept on this device). Help and the command search start it
 * again at any time.
 */
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { type Workspace, useWs } from "../store";

// ------------------------------------------------------------------ state

const HIDE_KEY = "solvor.tour.hidden";
let open = false;
let autoStarted = false;
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());

export function startTour(): void {
  open = true;
  emit();
}

export function closeTour(): void {
  open = false;
  emit();
}

function useTourOpen(): boolean {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => open,
    () => false,
  );
}

export function tourHidden(): boolean {
  try {
    return globalThis.localStorage?.getItem(HIDE_KEY) === "1";
  } catch {
    return false;
  }
}

export function setTourHidden(hidden: boolean): void {
  try {
    if (hidden) globalThis.localStorage?.setItem(HIDE_KEY, "1");
    else globalThis.localStorage?.removeItem(HIDE_KEY);
  } catch {
    // Storage unavailable: the choice lasts for this session only.
  }
}

/** Automated browsers and test sessions never get the automatic tour (it would cover the UI). */
function automated(): boolean {
  return typeof navigator !== "undefined" && navigator.webdriver === true;
}

// ------------------------------------------------------------------ steps

interface Step {
  /** CSS selectors of the area to light up (their union); none = a centred card. */
  targets: string[];
  title: string;
  body: string;
}

function steps(region: string): Step[] {
  return [
    {
      targets: [],
      title: "Welcome to Solvor GIS",
      body: `Maps, analysis and print anywhere in the world, with ready-made data for ${region} on hand. This short tour shows where things are; it takes about a minute.`,
    },
    {
      targets: ['[data-tour="search"]'],
      title: "Search for anything",
      body: "Find places, addresses and coordinates, or run any action by name. Press Ctrl+K from anywhere.",
    },
    {
      targets: ['[data-tour="nav"]'],
      title: "One panel per kind of work",
      body: "Data, layers, analysis, sharing, imagery, terrain and directions each have a panel. Alt+1 to Alt+0 open them.",
    },
    {
      targets: ['[data-tour="layers"]', ".layers-toggle"],
      title: "Layers",
      body: "Everything on the map, top layer first. Tick to show, drag to reorder, and click a name to style it or add labels.",
    },
    {
      targets: ['[data-tour="tools"]'],
      title: "Map tools",
      body: "Inspect features, select by box, polygon or distance, and measure. Escape always returns to Inspect.",
    },
    {
      targets: ['[data-testid="map"]'],
      title: "The map",
      body: "Click a building or place to see what is recorded about it. Scroll to zoom, drag to pan, right-drag to rotate.",
    },
    {
      targets: ['[data-tour="views"]'],
      title: "Compare, chart and print",
      body: "Put two maps side by side, chart a layer to filter the map, and lay out a page for PDF, SVG, PNG or GeoTIFF.",
    },
    {
      targets: ['[data-tour="nav-share"]'],
      title: "Share your work",
      body: "Publish a read-only map, download styles and legends, or package the project to use without a network.",
    },
    {
      targets: ['[data-testid="open-help"]'],
      title: "Help is always here",
      body: "Help explains each panel and lists the shortcuts. You can take this tour again from there.",
    },
  ];
}

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** The union of the step's visible targets, or null for a centred step. */
function boxOf(step: Step): Box | null {
  for (const sel of step.targets) {
    const els = [...document.querySelectorAll(sel)].filter((e) => (e as HTMLElement).offsetParent !== null || e.getClientRects().length);
    const rects = els.map((e) => e.getBoundingClientRect()).filter((r) => r.width > 0 && r.height > 0);
    if (!rects.length) continue;
    const x = Math.min(...rects.map((r) => r.left));
    const y = Math.min(...rects.map((r) => r.top));
    const w = Math.max(...rects.map((r) => r.right)) - x;
    const h = Math.max(...rects.map((r) => r.bottom)) - y;
    return { x, y, w, h };
  }
  return null;
}

// ------------------------------------------------------------------ component

export function ProductTour({ ws, auto }: { ws: Workspace; auto: boolean }) {
  const isOpen = useTourOpen();
  const mapReady = useWs(ws, (s) => s.mapReady);
  const region = useWs(ws, (s) => s.catalog.region.name);

  // Automatic start: once per app start, after the map is ready.
  useEffect(() => {
    if (!auto || autoStarted || !mapReady || tourHidden() || automated()) return;
    autoStarted = true;
    const t = setTimeout(startTour, 700);
    return () => clearTimeout(t);
  }, [auto, mapReady]);

  if (!isOpen) return null;
  return <TourOverlay all={steps(region.split(",")[0] ?? region)} />;
}

function TourOverlay({ all }: { all: Step[] }) {
  // Skip steps whose area is not on screen (e.g. a narrow layout without the toolbar).
  const [list] = useState(() => all.filter((s) => s.targets.length === 0 || boxOf(s) !== null));
  const [i, setI] = useState(0);
  const [hide, setHide] = useState(tourHidden);
  const [box, setBox] = useState<Box | null>(null);
  const [, relayout] = useState(0);
  const card = useRef<HTMLDivElement>(null);
  const next = useRef<HTMLButtonElement>(null);
  const restore = useRef<Element | null>(null);
  const step = list[i] as Step;
  const last = i === list.length - 1;

  const finish = () => {
    setTourHidden(hide);
    closeTour();
  };

  useEffect(() => {
    restore.current = document.activeElement;
    return () => (restore.current as HTMLElement | null)?.focus?.();
  }, []);

  useLayoutEffect(() => {
    setBox(boxOf(step));
    next.current?.focus();
  }, [step]);

  useEffect(() => {
    const on = () => {
      setBox(boxOf(step));
      relayout((n) => n + 1);
    };
    window.addEventListener("resize", on);
    return () => window.removeEventListener("resize", on);
  }, [step]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        finish();
      } else if (e.key === "ArrowRight" && !(e.target instanceof HTMLInputElement)) {
        e.preventDefault();
        e.stopPropagation();
        if (last) finish();
        else setI(i + 1);
      } else if (e.key === "ArrowLeft" && !(e.target instanceof HTMLInputElement) && i > 0) {
        e.preventDefault();
        e.stopPropagation();
        setI(i - 1);
      } else if (e.key === "Tab" && card.current) {
        // Keep focus inside the card while the tour is open.
        const f = [...card.current.querySelectorAll<HTMLElement>("button, input")].filter((x) => !x.hasAttribute("disabled"));
        const first = f[0];
        const end = f[f.length - 1];
        if (!first || !end) return;
        if (e.shiftKey && document.activeElement === first) {
          e.preventDefault();
          end.focus();
        } else if (!e.shiftKey && document.activeElement === end) {
          e.preventDefault();
          first.focus();
        }
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });

  // Card placement: beside the lit area where it fits (right, below, left, above), else centred.
  const pad = 8;
  const cw = Math.min(360, window.innerWidth - 32);
  const ch = card.current?.offsetHeight ?? 220;
  let style: React.CSSProperties = { width: cw, left: (window.innerWidth - cw) / 2, top: Math.max(16, (window.innerHeight - ch) / 2) };
  if (box) {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const clampY = (y: number) => Math.max(16, Math.min(vh - ch - 16, y));
    const clampX = (x: number) => Math.max(16, Math.min(vw - cw - 16, x));
    if (box.x + box.w + pad + 16 + cw <= vw && box.w < vw * 0.6) style = { width: cw, left: box.x + box.w + pad + 16, top: clampY(box.y) };
    else if (box.y + box.h + pad + 16 + ch <= vh) style = { width: cw, left: clampX(box.x + box.w / 2 - cw / 2), top: box.y + box.h + pad + 16 };
    else if (box.x - pad - 16 - cw >= 0 && box.w < vw * 0.6) style = { width: cw, left: box.x - pad - 16 - cw, top: clampY(box.y) };
    else if (box.y - pad - 16 - ch >= 0) style = { width: cw, left: clampX(box.x + box.w / 2 - cw / 2), top: box.y - pad - 16 - ch };
  }

  return (
    <div className="tour" data-testid="tour">
      {box ? (
        <div className="tour-spot" style={{ left: box.x - pad, top: box.y - pad, width: box.w + pad * 2, height: box.h + pad * 2 }} aria-hidden="true" />
      ) : (
        <div className="tour-dim" aria-hidden="true" />
      )}
      <div ref={card} className="tour-card" style={style} role="dialog" aria-modal="true" aria-labelledby="tour-title" aria-describedby="tour-body">
        <p className="tour-progress" aria-live="polite">
          {i + 1} of {list.length}
        </p>
        <h2 id="tour-title">{step.title}</h2>
        <p id="tour-body">{step.body}</p>
        <div className="tour-dots" aria-hidden="true">
          {list.map((s, k) => (
            <span key={s.title} className={k === i ? "on" : k < i ? "done" : ""} />
          ))}
        </div>
        <label className="tour-hide">
          <input type="checkbox" checked={hide} onChange={(e) => setHide(e.target.checked)} data-testid="tour-hide" />
          Don't show the tour when Solvor GIS starts
        </label>
        <div className="tour-actions">
          <button type="button" className="link-btn" data-tip="" onClick={finish} data-testid="tour-skip">
            {last ? "Close" : "Skip tour"}
          </button>
          <span className="tour-nav">
            {i > 0 && (
              <button type="button" className="btn" data-tip="" onClick={() => setI(i - 1)} data-testid="tour-back">
                Back
              </button>
            )}
            <button ref={next} type="button" className="btn primary" data-tip="" onClick={() => (last ? finish() : setI(i + 1))} data-testid="tour-next">
              {last ? "Finish" : "Next"}
            </button>
          </span>
        </div>
      </div>
    </div>
  );
}
