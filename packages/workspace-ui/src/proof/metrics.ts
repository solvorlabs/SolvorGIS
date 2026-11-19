/** Frame-time, long-task and network accounting used by the Phase 0 shell proof. */

export interface FrameStats {
  frames: number;
  seconds: number;
  p50Ms: number;
  p95Ms: number;
  maxMs: number;
  over25Ms: number;
  over40Ms: number;
  longTasks: number;
  longTasksOver150Ms: number;
  maxLongTaskMs: number;
}

function pct(sorted: number[], p: number): number {
  if (sorted.length === 0) return 0;
  const i = Math.min(sorted.length - 1, Math.max(0, Math.ceil((p / 100) * sorted.length) - 1));
  return sorted[i] ?? 0;
}

/** Record requestAnimationFrame deltas and long tasks while `drive` runs. */
export async function measureFrames(drive: () => Promise<void>): Promise<FrameStats> {
  const deltas: number[] = [];
  const long: number[] = [];
  let observer: PerformanceObserver | undefined;
  try {
    observer = new PerformanceObserver((list) => {
      for (const e of list.getEntries()) long.push(e.duration);
    });
    observer.observe({ type: "longtask", buffered: false });
  } catch {
    observer = undefined;
  }
  let last = performance.now();
  let running = true;
  const t0 = last;
  const tick = (t: number) => {
    deltas.push(t - last);
    last = t;
    if (running) requestAnimationFrame(tick);
  };
  requestAnimationFrame((t) => {
    last = t;
    requestAnimationFrame(tick);
  });
  await drive();
  running = false;
  observer?.disconnect();
  const seconds = (performance.now() - t0) / 1000;
  const sorted = [...deltas].sort((a, b) => a - b);
  return {
    frames: deltas.length,
    seconds,
    p50Ms: round(pct(sorted, 50)),
    p95Ms: round(pct(sorted, 95)),
    maxMs: round(sorted[sorted.length - 1] ?? 0),
    over25Ms: deltas.filter((d) => d > 25).length,
    over40Ms: deltas.filter((d) => d > 40).length,
    longTasks: long.length,
    longTasksOver150Ms: long.filter((d) => d > 150).length,
    maxLongTaskMs: round(Math.max(0, ...long)),
  };
}

export const round = (v: number, d = 2) => Math.round(v * 10 ** d) / 10 ** d;

export interface FetchRecord {
  host: string;
  status: number;
  range: string | null;
  contentRange: string | null;
  bytes: number;
  ms: number;
  error?: string;
}

/** Wrap window.fetch to account for every request the page makes (PMTiles and others). */
export function installFetchRecorder(): { records: FetchRecord[]; restore: () => void } {
  const records: FetchRecord[] = [];
  const original = window.fetch.bind(window);
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
    const range = headers.get("range");
    const host = safeHost(url);
    const t0 = performance.now();
    try {
      const res = await original(input, init);
      const rec: FetchRecord = {
        host,
        status: res.status,
        range,
        contentRange: res.headers.get("content-range"),
        bytes: Number(res.headers.get("content-length") ?? 0),
        ms: 0,
      };
      records.push(rec);
      res
        .clone()
        .arrayBuffer()
        .then((b) => {
          rec.bytes = b.byteLength;
          rec.ms = round(performance.now() - t0);
        })
        .catch(() => undefined);
      return res;
    } catch (e) {
      records.push({ host, status: 0, range, contentRange: null, bytes: 0, ms: round(performance.now() - t0), error: String(e) });
      throw e;
    }
  };
  return { records, restore: () => (window.fetch = original) };
}

function safeHost(url: string): string {
  try {
    const u = new URL(url, window.location.href);
    return `${u.protocol}//${u.host}`;
  } catch {
    return "invalid";
  }
}

export function summarizeFetches(records: FetchRecord[]) {
  const byHost: Record<string, { requests: number; bytes: number; ranged: number; status206: number; status200ForRange: number; aborted: number; failures: number }> = {};
  for (const r of records) {
    const h = (byHost[r.host] ??= { requests: 0, bytes: 0, ranged: 0, status206: 0, status200ForRange: 0, aborted: 0, failures: 0 });
    h.requests += 1;
    h.bytes += r.bytes;
    if (r.range) h.ranged += 1;
    if (r.status === 206) h.status206 += 1;
    if (r.range && r.status === 200) h.status200ForRange += 1;
    const aborted = r.status === 0 && /abort/i.test(r.error ?? "");
    if (aborted) h.aborted += 1;
    else if (r.status === 0 || r.status >= 400) h.failures += 1;
  }
  return byHost;
}
