/**
 * Downloads from online services (OpenStreetMap layers, elevation, population, online analysis),
 * tracked outside the panels so their progress survives switching panels.
 *
 * Each download has a key (what is being fetched, such as "osm:roads"); only one runs per key, so
 * a second click on the same button shows the running one instead of starting a copy. Downloads
 * that share a queue run one after another (the public OpenStreetMap server refuses many requests
 * at once). A download that finishes while nothing on screen shows it ends with a notice.
 */
import { useEffect, useState, useSyncExternalStore } from "react";
import { notify } from "./notify";
import type { Panel, Workspace } from "./store";

export type Box = [number, number, number, number];
export type DownloadStage = "queued" | "working" | "busy" | "saving" | "done" | "failed" | "cancelled";

export interface Download {
  id: number;
  ws: Workspace;
  key: string;
  /** What is being fetched, for messages: "Roads and paths". */
  label: string;
  /** The panel it was started from (its button shows that something is running). */
  panel?: Panel;
  queue?: string;
  stage: DownloadStage;
  /** What is happening now, in words. */
  text: string;
  /** When it was asked for, or when it left the queue; elapsed time counts from here. */
  startedAt: number;
  /** The area being fetched, outlined on the map while it runs. */
  bbox?: Box;
  cancellable: boolean;
  /** Set when finished: the outcome in words (success, failure or cancelled). */
  result?: string;
  action?: { label: string; run: () => void };
  retry?: () => void;
  controller: AbortController;
}

export interface Step {
  signal: AbortSignal;
  /** Report progress: what is happening now. */
  set(stage: "working" | "busy" | "saving", text: string): void;
}

export interface Outcome {
  /** The outcome in words, shown where the download was started. */
  text: string;
  action?: { label: string; run: () => void };
  /** True when the work already told the user (its own notice). */
  told?: boolean;
}

export interface DownloadSpec {
  key: string;
  label: string;
  panel?: Panel;
  queue?: string;
  bbox?: Box;
  cancellable?: boolean;
  /** The first words shown, before any progress: "Asking OpenStreetMap…". */
  text: string;
  run: (step: Step) => Promise<Outcome>;
}

const ACTIVE: DownloadStage[] = ["queued", "working", "busy", "saving"];
export const isActive = (d: Download | undefined | null): boolean => !!d && ACTIVE.includes(d.stage);

let items: Download[] = [];
let seq = 0;
const listeners = new Set<() => void>();
const watchers = new Map<string, number>();
const queues = new Map<string, Promise<void>>();

function emit(): void {
  listeners.forEach((l) => l());
}
function patch(id: number, p: Partial<Download>): void {
  items = items.map((d) => (d.id === id ? { ...d, ...p } : d));
  emit();
}
const get = (id: number) => items.find((d) => d.id === id);
const wkey = (ws: Workspace, key: string) => `${wsId(ws)}|${key}`;
const wsIds = new WeakMap<Workspace, number>();
let wsSeq = 0;
function wsId(ws: Workspace): number {
  let n = wsIds.get(ws);
  if (n === undefined) {
    n = ++wsSeq;
    wsIds.set(ws, n);
  }
  return n;
}

export function subscribeDownloads(l: () => void): () => void {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}
export const allDownloads = (): Download[] => items;

/** The latest download for a key (running or finished), if any. */
export function downloadFor(ws: Workspace, key: string): Download | undefined {
  for (let i = items.length - 1; i >= 0; i--) {
    const d = items[i];
    if (d && d.ws === ws && d.key === key) return d;
  }
  return undefined;
}

function position(d: Download): number {
  return items.filter((x) => x.queue === d.queue && x.stage === "queued" && x.id <= d.id).length;
}
const ordinal = (n: number) => (n === 1 ? "next" : n === 2 ? "2nd" : n === 3 ? "3rd" : `${n}th`);

function refreshQueueText(queue: string): void {
  items = items.map((d) => (d.queue === queue && d.stage === "queued" ? { ...d, text: `Waiting for the downloads before it (${ordinal(position(d))} in line)…` } : d));
}

/**
 * Start a download, or return the one already running for this key. Progress, the outcome and
 * a retry live in the tracker; panels read them with `useDownload`.
 */
export function startDownload(ws: Workspace, spec: DownloadSpec): Download {
  const running = downloadFor(ws, spec.key);
  if (running && isActive(running)) return running;
  const controller = new AbortController();
  const d: Download = {
    id: ++seq,
    ws,
    key: spec.key,
    label: spec.label,
    panel: spec.panel,
    queue: spec.queue,
    stage: spec.queue && items.some((x) => x.queue === spec.queue && isActive(x)) ? "queued" : "working",
    text: spec.text,
    startedAt: Date.now(),
    bbox: spec.bbox,
    cancellable: spec.cancellable ?? false,
    controller,
    retry: () => void startDownload(ws, spec),
  };
  // Keep the latest per key, and a short history.
  items = [...items.filter((x) => !(x.ws === ws && x.key === spec.key)), d].slice(-40);
  if (spec.queue) refreshQueueText(spec.queue);
  emit();

  const work = async () => {
    if (controller.signal.aborted) return;
    // Time counts from when it starts working (a queued one counted its wait).
    const cur = get(d.id);
    patch(d.id, { stage: "working", text: spec.text, startedAt: cur?.stage === "queued" ? Date.now() : (cur?.startedAt ?? Date.now()) });
    if (spec.queue) {
      refreshQueueText(spec.queue);
      emit();
    }
    const step: Step = {
      signal: controller.signal,
      set: (stage, text) => {
        if (!controller.signal.aborted) patch(d.id, { stage, text });
      },
    };
    try {
      const out = await spec.run(step);
      if (controller.signal.aborted) throw new Error("cancelled");
      patch(d.id, { stage: "done", result: out.text, action: out.action, text: out.text });
      if (!out.told && !watched(ws, spec.key)) notify(out.text, { tone: "success", action: out.action, ms: 8000 });
    } catch (e) {
      if (controller.signal.aborted) {
        patch(d.id, { stage: "cancelled", result: `${spec.label}: cancelled.`, text: "Cancelled." });
        return;
      }
      const msg = e instanceof Error ? e.message : String(e);
      const text = msg.charAt(0).toUpperCase() + msg.slice(1);
      patch(d.id, { stage: "failed", result: text, text });
      if (!watched(ws, spec.key)) notify(`${spec.label}: ${text}`, { tone: "error", action: { label: "Try again", run: () => void startDownload(ws, spec) } });
    }
  };
  if (spec.queue) {
    const prev = queues.get(spec.queue) ?? Promise.resolve();
    const mine = prev.then(work);
    queues.set(
      spec.queue,
      mine.catch(() => undefined),
    );
  } else {
    void work();
  }
  return d;
}

/** Stop a download: a queued one never starts; a running one stops at its next step. */
export function cancelDownload(id: number): void {
  const d = get(id);
  if (!d || !isActive(d) || !d.cancellable) return;
  d.controller.abort();
  patch(id, { stage: "cancelled", result: `${d.label}: cancelled.`, text: "Cancelled." });
  if (d.queue) {
    refreshQueueText(d.queue);
    emit();
  }
}

function watched(ws: Workspace, key: string): boolean {
  return (watchers.get(wkey(ws, key)) ?? 0) > 0;
}

/**
 * The latest download for a key, kept up to date. While a component shows it, the outcome is
 * shown there; when the component goes away mid-download, a notice says it carries on.
 */
export function useDownload(ws: Workspace, key: string): Download | undefined {
  const d = useSyncExternalStore(subscribeDownloads, () => downloadFor(ws, key));
  useEffect(() => {
    const k = wkey(ws, key);
    watchers.set(k, (watchers.get(k) ?? 0) + 1);
    return () => {
      const n = (watchers.get(k) ?? 1) - 1;
      if (n > 0) watchers.set(k, n);
      else watchers.delete(k);
      const cur = downloadFor(ws, key);
      if (n <= 0 && cur && isActive(cur)) notify(`${cur.label} is still downloading. You'll get a notice when it's done.`, { ms: 5000 });
    };
  }, [ws, key]);
  return d;
}

/** Running downloads of this workspace (for the map outline and the panel buttons). */
export function useActiveDownloads(ws: Workspace): Download[] {
  const all = useSyncExternalStore(subscribeDownloads, allDownloads);
  return all.filter((d) => d.ws === ws && isActive(d));
}

/** Seconds since `since`, ticking once a second while `on`. */
export function useElapsed(since: number, on: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!on) return;
    setNow(Date.now());
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [on, since]);
  return Math.max(0, Math.round((now - since) / 1000));
}

/** Elapsed time in words: "8 s", "1 min 5 s". */
export function elapsedText(s: number): string {
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60} s`;
}

/** Share of the view covered by a box (0–1), to tell whether a layer already covers the view. */
export function coverage(view: Box, b: Box): number {
  const w = Math.max(0, Math.min(view[2], b[2]) - Math.max(view[0], b[0]));
  const h = Math.max(0, Math.min(view[3], b[3]) - Math.max(view[1], b[1]));
  const a = (view[2] - view[0]) * (view[3] - view[1]);
  return a > 0 ? (w * h) / a : 0;
}

/** For tests: forget every download. */
export function resetDownloads(): void {
  items = [];
  queues.clear();
  watchers.clear();
  emit();
}
