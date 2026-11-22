/**
 * Short confirmations ("Layer removed · Undo", "Coordinates copied") shown at the bottom of the
 * window. They disappear by themselves; hovering or focusing one keeps it open.
 */
import { extStore } from "./extstore";

export type NoticeTone = "info" | "success" | "error";

export interface Notice {
  id: number;
  text: string;
  tone: NoticeTone;
  action?: { label: string; run: () => void };
  /** How long it stays, in milliseconds. */
  ms: number;
}

export const notices = extStore<Notice[]>([]);
let seq = 0;
const MAX = 3;

export function notify(text: string, opts: { tone?: NoticeTone; action?: Notice["action"]; ms?: number } = {}): number {
  const tone = opts.tone ?? "info";
  const ms = opts.ms ?? (tone === "error" ? 8000 : opts.action ? 7000 : 3500);
  const id = ++seq;
  // The same message again replaces the old one (and restarts its timer).
  const rest = notices.get().filter((n) => n.text !== text);
  notices.set([...rest, { id, text, tone, action: opts.action, ms }].slice(-MAX));
  return id;
}

export function dismissNotice(id: number): void {
  notices.set(notices.get().filter((n) => n.id !== id));
}

export function clearNotices(): void {
  notices.set([]);
}
