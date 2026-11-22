/**
 * Undo and redo for project changes: layers, styles, groups, basemap, bookmarks, layouts, charts,
 * units. Every change to the saved project document is recorded (rapid changes of the same kind,
 * such as dragging an opacity slider or typing a name, merge into one step). Moving the map is not
 * a step, and undo keeps the current view. Feature edits have their own history in the store of
 * the edited layer; while a layer is being edited, Ctrl+Z goes there instead.
 */
import type { ProjectDocument } from "@solvor/contracts";
import { useSyncExternalStore } from "react";
import { notify } from "./notify";
import type { Workspace } from "./store";
import { undoRedo } from "./userdata";

interface Entry {
  label: string;
  doc: ProjectDocument;
  at: number;
  /** Labelled automatically (may merge with the next change of the same kind). */
  auto: boolean;
}

interface History {
  undo: Entry[];
  redo: Entry[];
  muted: boolean;
  nextLabel: string | null;
  listeners: Set<() => void>;
  snapshot: { undo: string | null; redo: string | null };
}

/** Not undo steps: the camera, and the one-time first-use hint. Undo keeps their current value. */
const UNTRACKED = ["views", "firstUseTask"] as const;
const LIMIT = 100;
const MERGE_MS = 1200;

const LABELS: Record<string, string> = {
  layerTree: "Layer change",
  basemap: "Basemap change",
  bookmarks: "Bookmark change",
  name: "Project name change",
  coordinatePreferences: "Units change",
  layouts: "Print layout change",
  charts: "Chart change",
  dashboards: "Dashboard change",
  comparison: "Compare change",
  time: "Time change",
};

const all = new WeakMap<Workspace, History>();

function hist(ws: Workspace): History {
  let h = all.get(ws);
  if (!h) {
    h = { undo: [], redo: [], muted: false, nextLabel: null, listeners: new Set(), snapshot: { undo: null, redo: null } };
    all.set(ws, h);
  }
  return h;
}

function emit(h: History) {
  h.snapshot = { undo: h.undo.at(-1)?.label ?? null, redo: h.redo.at(-1)?.label ?? null };
  h.listeners.forEach((l) => l());
}

function changedKeys(a: ProjectDocument, b: ProjectDocument): string[] {
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  return [...keys].filter((k) => (a as unknown as Record<string, unknown>)[k] !== (b as unknown as Record<string, unknown>)[k]);
}

function labelFor(keys: string[]): string {
  if (keys.length === 1) return LABELS[keys[0] as string] ?? "Change";
  return "Change";
}

/** Record document changes of this workspace. Returns the function that stops recording. */
export function attachHistory(ws: Workspace): () => void {
  const h = hist(ws);
  return ws.subscribe((s, prev) => {
    if (s.doc === prev.doc || s.readOnly || h.muted) return;
    const keys = changedKeys(prev.doc, s.doc).filter((k) => !(UNTRACKED as readonly string[]).includes(k));
    if (!keys.length) return;
    const now = Date.now();
    const explicit = h.nextLabel;
    h.nextLabel = null;
    const label = explicit ?? labelFor(keys);
    const top = h.undo.at(-1);
    if (!explicit && top?.auto && top.label === label && now - top.at < MERGE_MS) {
      top.at = now;
    } else {
      h.undo.push({ label, doc: prev.doc, at: now, auto: !explicit });
      if (h.undo.length > LIMIT) h.undo.shift();
    }
    h.redo = [];
    emit(h);
  });
}

/** Name the next change ("Remove Buildings") and keep it as its own undo step. */
export function labelNext(ws: Workspace, label: string): void {
  hist(ws).nextLabel = label;
}

/** Make a named change. Returns a token for an "Undo" button that undoes exactly this change. */
export function change(ws: Workspace, label: string, fn: (d: ProjectDocument) => ProjectDocument): object | null {
  const h = hist(ws);
  const prevTop = h.undo.at(-1);
  labelNext(ws, label);
  ws.getState().update(fn);
  h.nextLabel = null;
  const top = h.undo.at(-1);
  return top && top !== prevTop ? top : null;
}

function restore(ws: Workspace, target: ProjectDocument) {
  const h = hist(ws);
  const cur = ws.getState().doc;
  const keep = Object.fromEntries(UNTRACKED.map((k) => [k, (cur as unknown as Record<string, unknown>)[k]]).filter(([, v]) => v !== undefined));
  const next = { ...Object.fromEntries(Object.entries(target).filter(([k]) => !(UNTRACKED as readonly string[]).includes(k))), ...keep };
  h.muted = true;
  try {
    ws.getState().update(() => next as unknown as ProjectDocument);
  } finally {
    h.muted = false;
  }
  // Settings of a layer that no longer exists close.
  const s = ws.getState();
  if (s.inspectorLayerId && !JSON.stringify(s.doc.layerTree).includes(`"${s.inspectorLayerId}"`)) ws.setState({ inspectorLayerId: null });
}

/** Undo the last project change; returns its label, or null when there is nothing to undo. */
export function undo(ws: Workspace): string | null {
  const h = hist(ws);
  const e = h.undo.pop();
  if (!e) return null;
  h.redo.push({ ...e, doc: ws.getState().doc });
  restore(ws, e.doc);
  emit(h);
  return e.label;
}

export function redo(ws: Workspace): string | null {
  const h = hist(ws);
  const e = h.redo.pop();
  if (!e) return null;
  h.undo.push({ ...e, doc: ws.getState().doc, at: 0, auto: false });
  restore(ws, e.doc);
  emit(h);
  return e.label;
}

/** Undo the change behind `token` if nothing was changed after it. */
export function undoChange(ws: Workspace, token: object | null): boolean {
  const h = hist(ws);
  if (!token || h.undo.at(-1) !== token) {
    notify("Can't undo this any more: other changes were made after it. Use Ctrl+Z to step back.", { tone: "error" });
    return false;
  }
  const label = undo(ws);
  if (label) notify(`Undone: ${label}`, { action: { label: "Redo", run: () => redoAction(ws) } });
  return true;
}

export function useHistory(ws: Workspace): { undo: string | null; redo: string | null } {
  const h = hist(ws);
  return useSyncExternalStore(
    (l) => {
      h.listeners.add(l);
      return () => {
        h.listeners.delete(l);
      };
    },
    () => h.snapshot,
    () => h.snapshot,
  );
}

/** Ctrl+Z: the edited layer's history while editing, else the project's. */
export function undoAction(ws: Workspace): void {
  const s = ws.getState();
  if (s.readOnly) return;
  if (s.editing) {
    void undoRedo(ws, s.editing.datasetId, "undo").then((out) => out && notify(`Undone: ${out.label}`, { action: { label: "Redo", run: () => void undoRedo(ws, s.editing?.datasetId ?? "", "redo") } }));
    return;
  }
  const label = undo(ws);
  if (label) notify(`Undone: ${label}`, { action: { label: "Redo", run: () => redoAction(ws) } });
  else notify("Nothing to undo");
}

/** Ctrl+Y / Ctrl+Shift+Z. */
export function redoAction(ws: Workspace): void {
  const s = ws.getState();
  if (s.readOnly) return;
  if (s.editing) {
    void undoRedo(ws, s.editing.datasetId, "redo").then((out) => out && notify(`Redone: ${out.label}`));
    return;
  }
  const label = redo(ws);
  if (label) notify(`Redone: ${label}`, { action: { label: "Undo", run: () => undoAction(ws) } });
  else notify("Nothing to redo");
}
