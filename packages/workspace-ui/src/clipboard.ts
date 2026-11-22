/** Copy to the clipboard, with a confirmation. Values are written as plain text (tab-separated
 * for tables, so they paste into spreadsheets as cells). */
import { notify } from "./notify";

function legacyCopy(text: string): boolean {
  if (typeof document === "undefined") return false;
  const ta = document.createElement("textarea");
  ta.value = text;
  ta.setAttribute("readonly", "");
  ta.style.position = "fixed";
  ta.style.opacity = "0";
  document.body.appendChild(ta);
  const prev = document.activeElement as HTMLElement | null;
  ta.select();
  let ok: boolean;
  try {
    ok = document.execCommand("copy");
  } catch {
    ok = false;
  }
  ta.remove();
  prev?.focus?.();
  return ok;
}

/** Copy `text`; `what` names it in the confirmation ("Coordinates copied"). */
export async function copyText(text: string, what = "Text"): Promise<boolean> {
  let ok: boolean;
  try {
    await navigator.clipboard.writeText(text);
    ok = true;
  } catch {
    ok = legacyCopy(text);
  }
  if (ok) notify(`${what} copied`, { tone: "success", ms: 2200 });
  else notify("Copying isn't allowed here. Select the text and press Ctrl+C.", { tone: "error" });
  return ok;
}

/** True for fields where typing happens (they keep their own copy and undo); not checkboxes,
 * radio buttons or sliders. */
export function isTextField(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false;
  if (t.isContentEditable || t instanceof HTMLTextAreaElement || t instanceof HTMLSelectElement) return true;
  return t instanceof HTMLInputElement && !["checkbox", "radio", "range", "button", "submit", "reset", "color", "file"].includes(t.type);
}

/** One cell of tab-separated text: tabs and line breaks become spaces. */
export function cell(v: unknown): string {
  if (v === null || v === undefined) return "";
  const s = typeof v === "object" ? JSON.stringify(v) : String(v);
  return s.replace(/[\t\r\n]+/g, " ");
}

/** Rows of values as tab-separated text with a header line. */
export function toTsv(header: string[], rows: unknown[][]): string {
  return [header.map(cell).join("\t"), ...rows.map((r) => r.map(cell).join("\t"))].join("\n");
}

/** Feature attributes as "name<TAB>value" lines. */
export function attributesText(props: Record<string, unknown>): string {
  return Object.entries(props)
    .filter(([k, v]) => k !== "mvt_id" && v !== null && v !== "")
    .map(([k, v]) => `${k}\t${cell(v)}`)
    .join("\n");
}
