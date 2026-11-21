/**
 * The UTC time model on the client (mirrors `rust/workspace-data/src/time.rs`, decision 0019).
 * Stored times are `YYYY-MM-DDTHH:MM:SSZ`, so they compare as text. A frame is the half-open
 * interval [start, end): a row at exactly `end` belongs to the next frame, never to two.
 */
import type { TimeSlider } from "@solvor/contracts";
import type { DatasetRecord, TimeInfo } from "./data";

export type Step = TimeSlider["step"];
export interface Interval {
  start: string;
  end: string;
}

/** Parse an instant: RFC 3339 with any offset, `YYYY-MM-DD[ HH:MM[:SS]]` (UTC) or `YYYYMMDD`. */
export function parseTime(s: string): Date | null {
  const t = s.trim();
  const n = (x: string | undefined) => Number(x ?? 0);
  let m = /^(\d{4})(\d{2})(\d{2})$/.exec(t);
  if (m) return new Date(Date.UTC(n(m[1]), n(m[2]) - 1, n(m[3])));
  m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(t);
  if (m) return new Date(Date.UTC(n(m[1]), n(m[2]) - 1, n(m[3])));
  m = /^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?(Z|[+-]\d{2}:?\d{2})?$/.exec(t);
  if (!m) return null;
  const base = Date.UTC(n(m[1]), n(m[2]) - 1, n(m[3]), n(m[4]), n(m[5]), n(m[6]));
  const tz = m[7];
  if (!tz || tz === "Z") return new Date(base);
  const sign = tz.startsWith("-") ? -1 : 1;
  const hh = +tz.slice(1, 3);
  const mm = +tz.slice(-2);
  return new Date(base - sign * (hh * 60 + mm) * 60_000);
}

export function formatTime(d: Date): string {
  return `${d.toISOString().slice(0, 19)}Z`;
}

export function normalizeTime(s: string): string | null {
  const d = parseTime(s);
  return d && !Number.isNaN(d.getTime()) ? formatTime(d) : null;
}

export function contains(i: Interval, t: string): boolean {
  const n = normalizeTime(t);
  return n !== null && n >= i.start && n < i.end;
}

/** Does the content [a, b) (or the instant a) overlap the frame? */
export function overlaps(i: Interval, a: string, b?: string | null): boolean {
  const na = normalizeTime(a);
  if (!na) return false;
  const nb = b ? normalizeTime(b) : null;
  if (nb && nb > na) return na < i.end && nb > i.start;
  return na >= i.start && na < i.end;
}

const q = (f: string) => `"${f.replace(/"/g, '""')}"`;

/** Filter expression for rows of a dataset inside the frame. */
export function timeFilter(i: Interval, t: TimeInfo): string | null {
  if (!t.field) return null;
  if (t.endField) return `${q(t.field)} < '${i.end}' AND ${q(t.endField)} > '${i.start}'`;
  return `${q(t.field)} >= '${i.start}' AND ${q(t.field)} < '${i.end}'`;
}

function floorTo(d: Date, step: Step): Date {
  const y = d.getUTCFullYear();
  const m = d.getUTCMonth();
  const day = d.getUTCDate();
  switch (step) {
    case "hour":
      return new Date(Date.UTC(y, m, day, d.getUTCHours()));
    case "day":
      return new Date(Date.UTC(y, m, day));
    case "week": {
      const wd = (d.getUTCDay() + 6) % 7; // Monday = 0
      return new Date(Date.UTC(y, m, day - wd));
    }
    case "month":
      return new Date(Date.UTC(y, m, 1));
    default:
      return new Date(Date.UTC(y, 0, 1));
  }
}

function addStep(d: Date, step: Step): Date {
  const y = d.getUTCFullYear();
  const m = d.getUTCMonth();
  switch (step) {
    case "hour":
      return new Date(d.getTime() + 3_600_000);
    case "day":
      return new Date(Date.UTC(y, m, d.getUTCDate() + 1, d.getUTCHours()));
    case "week":
      return new Date(Date.UTC(y, m, d.getUTCDate() + 7));
    case "month":
      return new Date(Date.UTC(y, m + 1, 1));
    default:
      return new Date(Date.UTC(y + 1, 0, 1));
  }
}

/** Frames covering [start, end) at a step, aligned to calendar boundaries (UTC). */
export function frames(start: string, end: string, step: Step, max = 5000): Interval[] {
  const a = parseTime(start);
  const b = parseTime(end);
  if (!a || !b || b <= a) return [];
  const out: Interval[] = [];
  let t = floorTo(a, step);
  while (t < b && out.length <= max) {
    const n = addStep(t, step);
    out.push({ start: formatTime(t), end: formatTime(n) });
    t = n;
  }
  return out;
}

/** The current frame of the project's time slider, when it is on. */
export function currentFrame(s: TimeSlider | undefined): Interval | null {
  if (!s?.enabled) return null;
  const f = frames(s.start, s.end, s.step);
  return f[Math.min(s.frame ?? 0, f.length - 1)] ?? null;
}

/** Overall time range of the datasets that carry a time. */
export function rangeOf(datasets: DatasetRecord[]): Interval | null {
  let lo: string | null = null;
  let hi: string | null = null;
  for (const d of datasets) {
    const t = d.time;
    if (!t?.start) continue;
    const a = t.start;
    const b = t.end ?? t.start;
    if (!lo || a < lo) lo = a;
    if (!hi || b > hi) hi = b;
  }
  if (!lo || !hi) return null;
  // An instant-only range still needs a non-empty interval.
  if (hi <= lo) hi = formatTime(new Date((parseTime(lo)?.getTime() ?? 0) + 86_400_000));
  return { start: lo, end: hi };
}

export const PRODUCT_LABEL: Record<TimeInfo["product"], string> = {
  observation: "Observation",
  forecast: "Forecast (model output)",
  reanalysis: "Reanalysis (modelled)",
  imagery: "Imagery",
  derived: "Derived",
};

/** Readable frame label, e.g. "13 Jun 2025 (UTC)" or "2025-06-13 10:00–11:00 UTC". */
export function frameLabel(i: Interval, step: Step): string {
  const d = parseTime(i.start);
  if (!d) return i.start;
  const date = d.toISOString().slice(0, 10);
  if (step === "hour") return `${date} ${i.start.slice(11, 16)}–${i.end.slice(11, 16)} UTC`;
  if (step === "day") return `${date} (UTC day)`;
  if (step === "week") return `week of ${date} (UTC)`;
  if (step === "month") return `${date.slice(0, 7)} (UTC)`;
  return `${date.slice(0, 4)} (UTC)`;
}
