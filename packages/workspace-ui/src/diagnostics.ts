/**
 * What the app knows about itself (set by the host at start-up) and a small in-memory log of
 * errors, used by About and by "Report a problem". Nothing here leaves the device by itself: a
 * report is built only when the person asks, shown in full, and then copied or saved by them.
 */
import { getThemePref } from "./theme";
import type { Workspace } from "./store";

export interface HostInfo {
  app: string;
  version: string;
  host: "desktop" | "web";
  /** "Windows", "macOS", … (desktop) or the browser (web). */
  platform: string;
  /** Extra lines for About and reports (webview version, architecture, …). */
  details: Record<string, string>;
  /** Desktop: open full screen at start-up (the preference) and apply it now. */
  fullscreen?: { startup: boolean; set(on: boolean): void };
  /** Save a text file somewhere the person can find it; resolves to a message ("Saved C:\…"). */
  saveFile?: (name: string, text: string) => Promise<string>;
  /** Desktop: signed app updates, checked only when the person asks. */
  updates?: {
    check(): Promise<{ current: string; available: { version: string; notes?: string | null; date?: string | null } | null }>;
    /** Download, verify the signature, install and restart. */
    install(): Promise<void>;
  };
}

let info: HostInfo = { app: "Solvor GIS", version: "0.2.0", host: "web", platform: browserName(), details: {} };

export function setHostInfo(patch: Partial<HostInfo>): void {
  info = { ...info, ...patch, details: { ...info.details, ...(patch.details ?? {}) } };
}

export function hostInfo(): HostInfo {
  return info;
}

function browserName(): string {
  if (typeof navigator === "undefined") return "unknown";
  const ua = navigator.userAgent;
  const m = /(Edg|Firefox|Chrome|Safari)\/(\d+)/.exec(ua);
  const name = m ? ({ Edg: "Edge", Firefox: "Firefox", Chrome: "Chrome", Safari: "Safari" } as Record<string, string>)[m[1] as string] : "Browser";
  return m ? `${name} ${m[2]}` : name ?? "Browser";
}

// ------------------------------------------------------------------ error log

export interface LogEntry {
  at: string;
  where: string;
  message: string;
  stack?: string;
}

const LOG_MAX = 50;
const log: LogEntry[] = [];
let captured = false;

const clip = (s: string, n: number) => (s.length > n ? `${s.slice(0, n)}…` : s);

export function logError(where: string, err: unknown, extra?: string): void {
  const e = err instanceof Error ? err : new Error(typeof err === "string" ? err : JSON.stringify(err));
  log.push({ at: new Date().toISOString(), where, message: clip(e.message || String(err), 500), stack: clip([e.stack, extra].filter(Boolean).join("\n"), 3000) || undefined });
  if (log.length > LOG_MAX) log.shift();
}

export function errorLog(): readonly LogEntry[] {
  return log;
}

/** Keep uncaught errors and failed promises in the log (idempotent). */
export function installErrorCapture(): void {
  if (captured || typeof window === "undefined") return;
  captured = true;
  window.addEventListener("error", (e) => logError("window", e.error ?? e.message));
  window.addEventListener("unhandledrejection", (e) => logError("promise", e.reason));
}

// ------------------------------------------------------------------ report

function webglRenderer(): string | undefined {
  try {
    const canvas = document.querySelector<HTMLCanvasElement>(".maplibregl-canvas");
    const gl = (canvas?.getContext("webgl2") ?? canvas?.getContext("webgl")) as WebGLRenderingContext | null;
    if (!gl) return undefined;
    const ext = gl.getExtension("WEBGL_debug_renderer_info");
    return String(gl.getParameter(ext ? ext.UNMASKED_RENDERER_WEBGL : gl.RENDERER));
  } catch {
    return undefined;
  }
}

/**
 * The report as readable text. It holds the app and system description, the state of the open
 * workspace without names, places or coordinates, and the recent errors.
 */
export function buildReport(opts: { description: string; details: boolean; ws?: Workspace | null }): string {
  const lines: string[] = ["Solvor GIS problem report", `Created: ${new Date().toISOString()}`, ""];
  lines.push("What happened:", opts.description.trim() || "(not described)", "");
  if (!opts.details) return lines.join("\n");
  lines.push("App:");
  lines.push(`  ${info.app} ${info.version} (${info.host === "desktop" ? "desktop" : "web"}, ${info.platform})`);
  for (const [k, v] of Object.entries(info.details)) lines.push(`  ${k}: ${v}`);
  lines.push("", "System:");
  if (typeof navigator !== "undefined") {
    lines.push(`  User agent: ${navigator.userAgent}`);
    lines.push(`  Language: ${navigator.language}`);
    lines.push(`  Online: ${navigator.onLine ? "yes" : "no"}`);
  }
  if (typeof window !== "undefined") {
    lines.push(`  Screen: ${window.screen.width}×${window.screen.height} at ${window.devicePixelRatio}×, window ${window.innerWidth}×${window.innerHeight}`);
  }
  lines.push(`  Theme: ${getThemePref()}`);
  const gpu = typeof document !== "undefined" ? webglRenderer() : undefined;
  if (gpu) lines.push(`  Graphics: ${gpu}`);
  const s = opts.ws?.getState();
  if (s) {
    let layers = 0;
    const walk = (ns: typeof s.doc.layerTree) => ns.forEach((n) => (n.kind === "group" ? walk(n.children) : layers++));
    walk(s.doc.layerTree);
    lines.push("", "Workspace:");
    lines.push(`  Data set: ${s.catalog.id} ${s.catalog.version}`);
    lines.push(`  Connection: ${s.transport.kind === "local" ? "on this device" : "hosted"}${s.transport.offline ? ", offline" : ""}`);
    lines.push(`  Project format: ${s.doc.schemaVersion}, revision ${s.revision}, ${s.saveState}`);
    lines.push(`  Layers: ${layers}, own data sets: ${Object.keys(s.datasets).length}`);
    lines.push(`  Open: ${s.panel ?? "no panel"}, tool ${s.mode}${s.editing ? ", editing" : ""}${s.view3d.enabled ? ", 3D" : ""}`);
    if (s.saveMessage) lines.push(`  Save message: ${s.saveMessage}`);
  }
  lines.push("", `Recent errors (${log.length}):`);
  if (!log.length) lines.push("  none");
  for (const e of log.slice(-20)) {
    lines.push(`  [${e.at}] ${e.where}: ${e.message}`);
    if (e.stack) lines.push(...e.stack.split("\n").slice(0, 12).map((l) => `      ${l.trim()}`));
  }
  return lines.join("\n");
}

/** Save the report with the host's file saver, or as a browser download. */
export async function saveReport(text: string): Promise<string> {
  const name = `sgis-problem-report-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-")}.txt`;
  if (info.saveFile) return info.saveFile(name, text);
  const url = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
  return `Downloaded ${name}`;
}
