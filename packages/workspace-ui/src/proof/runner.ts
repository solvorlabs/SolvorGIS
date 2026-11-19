/**
 * Phase 0 desktop shell proof, run inside the real webview.
 *
 * 1. Environment: WebGL2, workers, OffscreenCanvas, ImageBitmap.
 * 2. 2D: PMTiles basemap (network ranges online / verified local bytes offline), frame trace.
 * 3. 3D: terrain from native DEM tiles + building extrusions, elevation probe, frame trace.
 * 4. Split view: two dates side by side with linked navigation (origin tag, rAF coalescing).
 * 5. Binary transfer overhead over the solvor:// protocol.
 * Memory is sampled by the host over the whole process tree at each checkpoint.
 */
import { Map as MlMap, addProtocol, getVersion, setWorkerUrl } from "maplibre-gl";
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?url";
import { Protocol } from "pmtiles";
import type { ProofScenario, Transport } from "../transport";
import { type FrameStats, installFetchRecorder, measureFrames, round, summarizeFetches } from "./metrics";
import { buildingExtrusionLayer, proofStyle } from "./style";

let protocolInstalled = false;

function once<T>(map: MlMap, ev: "load" | "moveend"): Promise<T> {
  return new Promise((resolve) => map.once(ev, (e: unknown) => resolve(e as T)));
}

/** Resolve once the map has rendered with every visible tile loaded (race-free). */
function settled(map: MlMap): Promise<void> {
  return new Promise((resolve) => {
    const check = () => {
      if (map.loaded() && !map.isMoving()) {
        resolve();
        return true;
      }
      return false;
    };
    if (check()) return;
    const onIdle = () => resolve();
    map.once("idle", onIdle);
    map.triggerRepaint();
  });
}

async function withTimeout<T>(p: Promise<T>, ms: number, label: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const t = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${label} timed out after ${ms} ms`)), ms);
  });
  try {
    return await Promise.race([p, t]);
  } finally {
    clearTimeout(timer);
  }
}

async function ease(map: MlMap, opts: Parameters<MlMap["easeTo"]>[0]) {
  const done = once(map, "moveend");
  map.easeTo(opts);
  await done;
}

function environment() {
  const canvas = document.createElement("canvas");
  const gl = canvas.getContext("webgl2");
  let renderer: string | null = null;
  let vendor: string | null = null;
  if (gl) {
    const ext = gl.getExtension("WEBGL_debug_renderer_info");
    renderer = ext ? String(gl.getParameter(ext.UNMASKED_RENDERER_WEBGL)) : String(gl.getParameter(gl.RENDERER));
    vendor = ext ? String(gl.getParameter(ext.UNMASKED_VENDOR_WEBGL)) : String(gl.getParameter(gl.VENDOR));
  }
  return {
    userAgent: navigator.userAgent,
    devicePixelRatio: window.devicePixelRatio,
    viewport: [window.innerWidth, window.innerHeight],
    webgl2: Boolean(gl),
    maxTextureSize: gl ? gl.getParameter(gl.MAX_TEXTURE_SIZE) : null,
    renderer,
    vendor,
    offscreenCanvas: typeof OffscreenCanvas !== "undefined",
    createImageBitmap: typeof createImageBitmap === "function",
    hardwareConcurrency: navigator.hardwareConcurrency,
    maplibre: getVersion(),
  };
}

async function workerRoundTrip(): Promise<{ ok: boolean; ms: number; error?: string }> {
  const t0 = performance.now();
  try {
    const src = "self.onmessage = (e) => self.postMessage(e.data.byteLength);";
    const url = URL.createObjectURL(new Blob([src], { type: "text/javascript" }));
    const w = new Worker(url);
    const buf = new ArrayBuffer(8 << 20);
    const n = await withTimeout(
      new Promise<number>((resolve, reject) => {
        w.onmessage = (e) => resolve(e.data as number);
        w.onerror = (e) => reject(new Error(e.message));
        w.postMessage(buf, [buf]);
      }),
      5000,
      "worker",
    );
    w.terminate();
    URL.revokeObjectURL(url);
    return { ok: n === 8 << 20, ms: round(performance.now() - t0) };
  } catch (e) {
    return { ok: false, ms: round(performance.now() - t0), error: String(e) };
  }
}

async function transferBench(t: Transport, s: ProofScenario) {
  const results: Record<string, unknown> = {};
  for (const [label, size, n] of [
    ["64KiB", 64 << 10, 100],
    ["1MiB", 1 << 20, 30],
    ["8MiB", 8 << 20, 6],
  ] as const) {
    const t0 = performance.now();
    let bytes = 0;
    for (let i = 0; i < n; i++) {
      const r = await fetch(t.resourceUrl(`bench/${size}`));
      bytes += (await r.arrayBuffer()).byteLength;
    }
    const ms = performance.now() - t0;
    results[label] = { requests: n, bytes, msPerRequest: round(ms / n), mibPerSecond: round(bytes / 1048576 / (ms / 1000)) };
  }
  if (s.benchPackId) {
    const url = t.resourceUrl(`pack/${s.benchPackId}`);
    const t0 = performance.now();
    let bytes = 0;
    const chunk = 1 << 20;
    for (let i = 0; i < 24; i++) {
      const r = await fetch(url, { headers: { Range: `bytes=${i * chunk}-${(i + 1) * chunk - 1}` } });
      if (r.status !== 206) throw new Error(`pack range returned ${r.status}`);
      bytes += (await r.arrayBuffer()).byteLength;
    }
    const ms = performance.now() - t0;
    results["packRange1MiB"] = { requests: 24, bytes, msPerRequest: round(ms / 24), mibPerSecond: round(bytes / 1048576 / (ms / 1000)) };
  }
  return results;
}

function makeContainer(root: HTMLElement, left: string, width: string): HTMLDivElement {
  const d = document.createElement("div");
  Object.assign(d.style, { position: "absolute", top: "0", bottom: "0", left, width });
  root.appendChild(d);
  return d;
}

/** Link two maps: a move on one is applied to the other once per animation frame, tagged so it never echoes. */
function linkMaps(a: MlMap, b: MlMap) {
  const stats = { applied: 0, echoesSuppressed: 0 };
  let pending: { src: MlMap; dst: MlMap } | null = null;
  let raf = 0;
  const flush = () => {
    raf = 0;
    if (!pending) return;
    const { src, dst } = pending;
    pending = null;
    dst.jumpTo({ center: src.getCenter(), zoom: src.getZoom(), bearing: src.getBearing(), pitch: src.getPitch() }, { solvorOrigin: "link" });
    stats.applied += 1;
  };
  const handler = (src: MlMap, dst: MlMap) => (e: object) => {
    if ((e as { solvorOrigin?: string }).solvorOrigin === "link") {
      stats.echoesSuppressed += 1;
      return;
    }
    pending = { src, dst };
    if (!raf) raf = requestAnimationFrame(flush);
  };
  const ha = handler(a, b);
  const hb = handler(b, a);
  a.on("move", ha);
  b.on("move", hb);
  return { stats, unlink: () => (a.off("move", ha), b.off("move", hb)) };
}

async function trace2d(map: MlMap, base: { center: [number, number]; zoom: number }, seconds: number): Promise<FrameStats> {
  const per = (seconds * 1000) / 4;
  return measureFrames(async () => {
    await ease(map, { center: [base.center[0] + 0.012, base.center[1]], zoom: base.zoom + 1, duration: per });
    await ease(map, { center: [base.center[0] + 0.012, base.center[1] - 0.008], zoom: base.zoom + 0.5, duration: per });
    await ease(map, { center: [base.center[0] - 0.01, base.center[1] - 0.004], zoom: base.zoom - 0.5, duration: per });
    await ease(map, { center: base.center, zoom: base.zoom, duration: per });
  });
}

export interface ProofReport {
  scenario: ProofScenario;
  environment: ReturnType<typeof environment>;
  worker: Awaited<ReturnType<typeof workerRoundTrip>>;
  timings: Record<string, number>;
  frames: Record<string, FrameStats>;
  terrain: Record<string, unknown>;
  split: Record<string, unknown>;
  transfer: Record<string, unknown>;
  memory: Record<string, unknown>;
  network: ReturnType<typeof summarizeFetches>;
  networkBlockCanary: Record<string, unknown> | null;
  cspViolations: string[];
  errors: string[];
  passed: boolean;
}

const diagnostics = { errors: [] as string[], csp: [] as string[], fetches: null as null | ReturnType<typeof installFetchRecorder>, stage: "init" };

/** Errors, CSP violations and requests seen so far (used when the proof aborts). */
export function proofDiagnostics() {
  return {
    stage: diagnostics.stage,
    errors: diagnostics.errors,
    cspViolations: diagnostics.csp,
    network: diagnostics.fetches ? summarizeFetches(diagnostics.fetches.records) : null,
    requests: diagnostics.fetches?.records.slice(0, 50) ?? [],
  };
}

export async function runProof(t: Transport, s: ProofScenario, root: HTMLElement, processStartUnixMs: number): Promise<ProofReport> {
  const errors = diagnostics.errors;
  const csp = diagnostics.csp;
  document.addEventListener("securitypolicyviolation", (e) => csp.push(`${e.violatedDirective} ${e.blockedURI}`));
  window.addEventListener("error", (e) => errors.push(String(e.message)));
  window.addEventListener("unhandledrejection", (e) => errors.push(String(e.reason)));
  const fetches = installFetchRecorder();
  diagnostics.fetches = fetches;
  const timings: Record<string, number> = { scriptStartSinceProcessStartMs: round(Date.now() - processStartUnixMs) };
  const memory: Record<string, unknown> = { atStart: await t.sampleMemory() };
  const traceSeconds = s.traceSeconds ?? 6;

  if (!protocolInstalled) {
    // MapLibre 6 loads its worker as a separate ES module; bundlers must emit it and pass its URL.
    setWorkerUrl(maplibreWorkerUrl);
    addProtocol("pmtiles", new Protocol().tile);
    protocolInstalled = true;
  }
  const env = environment();
  const worker = await workerRoundTrip();

  diagnostics.stage = "2d";
  // --- 2D ------------------------------------------------------------------
  const c1 = makeContainer(root, "0", "100%");
  const map = new MlMap({ container: c1, style: proofStyle(t, s, null), center: s.view.center, zoom: s.view.zoom, attributionControl: { compact: false } });
  map.on("error", (e) => errors.push(`map: ${String(e.error?.message ?? e)}`));
  await withTimeout(once(map, "load"), 30000, "map load");
  timings.mapLoadSinceProcessStartMs = round(Date.now() - processStartUnixMs);
  await withTimeout(settled(map), 60000, "first idle");
  timings.firstIdleSinceProcessStartMs = round(Date.now() - processStartUnixMs);
  memory.after2dLoad = await t.sampleMemory();
  const frames: Record<string, FrameStats> = {};
  frames.pan2d = await trace2d(map, s.view, traceSeconds);
  await withTimeout(settled(map), 60000, "2d idle");

  diagnostics.stage = "3d";
  // --- 3D terrain + extrusions ---------------------------------------------
  const terrain: Record<string, unknown> = {};
  map.setTerrain({ source: "dem", exaggeration: 1 });
  map.addLayer(buildingExtrusionLayer);
  await ease(map, { center: s.terrainProbe.lngLat, zoom: 15, pitch: 60, bearing: -20, duration: 1500 });
  await withTimeout(settled(map), 60000, "3d idle");
  const elevation = map.queryTerrainElevation(s.terrainProbe.lngLat);
  const extruded = map.queryRenderedFeatures({ layers: ["buildings-3d"] }).length;
  terrain.terrainActive = map.getTerrain() !== null;
  terrain.probeElevationM = elevation === null ? null : round(elevation, 1);
  terrain.probeExpectedRangeM = [s.terrainProbe.minM, s.terrainProbe.maxM];
  terrain.probeWithinRange = elevation !== null && elevation >= s.terrainProbe.minM && elevation <= s.terrainProbe.maxM;
  terrain.renderedExtrusions = extruded;
  memory.after3d = await t.sampleMemory();
  map.setTerrain({ source: "dem", exaggeration: 1.5 });
  frames.orbit3d = await measureFrames(async () => {
    const per = (traceSeconds * 1000) / 3;
    await ease(map, { bearing: 60, duration: per });
    await ease(map, { bearing: 140, pitch: 50, zoom: 14.5, duration: per });
    await ease(map, { bearing: -20, pitch: 60, zoom: 15, duration: per });
  });
  map.setTerrain(null);
  map.remove();
  c1.remove();
  memory.after3dRemoved = await t.sampleMemory();

  diagnostics.stage = "split";
  // --- Split view ----------------------------------------------------------
  const imageryIds = Object.entries(s.rasters).filter(([, v]) => v.kind === "rgb").map(([k]) => k).sort();
  const split: Record<string, unknown> = { layers: imageryIds };
  const left = makeContainer(root, "0", "50%");
  const right = makeContainer(root, "50%", "50%");
  const a = new MlMap({ container: left, style: proofStyle(t, s, imageryIds[0] ?? null), center: s.view.center, zoom: s.view.zoom });
  const b = new MlMap({ container: right, style: proofStyle(t, s, imageryIds[1] ?? null), center: s.view.center, zoom: s.view.zoom });
  for (const m of [a, b]) m.on("error", (e) => errors.push(`split: ${String(e.error?.message ?? e)}`));
  await withTimeout(Promise.all([settled(a), settled(b)]), 60000, "split idle");
  memory.splitLoaded = await t.sampleMemory();
  const link = linkMaps(a, b);
  let lagFrames = 0;
  let maxLagDeg = 0;
  let sampled = 0;
  let sampling = true;
  const sample = () => {
    const ca = a.getCenter();
    const cb = b.getCenter();
    const d = Math.hypot(ca.lng - cb.lng, ca.lat - cb.lat);
    sampled += 1;
    if (d > 1e-9) lagFrames += 1;
    maxLagDeg = Math.max(maxLagDeg, d);
    if (sampling) requestAnimationFrame(sample);
  };
  requestAnimationFrame(sample);
  frames.split = await trace2d(a, s.view, traceSeconds);
  sampling = false;
  await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  const ca = a.getCenter();
  const cb = b.getCenter();
  split.finalCenterDeltaDeg = Math.hypot(ca.lng - cb.lng, ca.lat - cb.lat);
  split.finalZoomDelta = Math.abs(a.getZoom() - b.getZoom());
  split.linkApplied = link.stats.applied;
  split.echoesSuppressed = link.stats.echoesSuppressed;
  split.framesSampled = sampled;
  split.framesWithLag = lagFrames;
  split.maxLagDeg = maxLagDeg;
  // Independent mode: after unlinking, moving A must not move B.
  link.unlink();
  const before = b.getCenter();
  await ease(a, { center: [s.view.center[0] + 0.01, s.view.center[1]], duration: 300 });
  split.independentAfterUnlink = b.getCenter().lng === before.lng && b.getCenter().lat === before.lat;
  memory.splitAfterTrace = await t.sampleMemory();
  a.remove();
  b.remove();
  left.remove();
  right.remove();

  diagnostics.stage = "transfer";
  // --- Transfer overhead ---------------------------------------------------
  const transfer = await transferBench(t, s);
  memory.atEnd = await t.sampleMemory();
  fetches.restore();

  // Offline canary: a direct request to a public host must fail at the transport/OS-level
  // block (WebView2 proxy + resolver rules set by the proof harness), not merely be avoided.
  let networkBlockCanary: Record<string, unknown> | null = null;
  if (t.offline) {
    const t0 = performance.now();
    try {
      const r = await fetch("https://pmtiles.io/", { cache: "no-store" });
      networkBlockCanary = { blocked: false, status: r.status, ms: round(performance.now() - t0) };
    } catch (e) {
      networkBlockCanary = { blocked: true, error: String(e), ms: round(performance.now() - t0) };
    }
  }

  const network = summarizeFetches(fetches.records);
  const externalHosts = Object.keys(network).filter((h) => !h.includes("solvor") && !h.includes("localhost") && !h.startsWith("blob:"));
  const offlineClean = !t.offline || externalHosts.length === 0;
  const passed =
    env.webgl2 &&
    worker.ok &&
    terrain.terrainActive === true &&
    terrain.probeWithinRange === true &&
    extruded > 0 &&
    split.finalCenterDeltaDeg === 0 &&
    split.independentAfterUnlink === true &&
    offlineClean &&
    (!t.offline || networkBlockCanary?.blocked === true) &&
    csp.length === 0;
  if (t.offline && !offlineClean) errors.push(`offline run contacted ${externalHosts.join(", ")}`);
  return { scenario: s, environment: env, worker, timings, frames, terrain, split, transfer, memory, network, networkBlockCanary, cspViolations: csp, errors, passed };
}
