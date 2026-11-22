/** Undo history, notices, copy formats, layer duplication and the problem report. */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { DataSetCatalog, ProjectDocument } from "@solvor/contracts";
import { describe, expect, it } from "vitest";

const store = new Map<string, string>();
Object.assign(globalThis, {
  localStorage: { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => store.set(k, v), removeItem: (k: string) => store.delete(k) },
});

const { attachHistory, change, redo, undo, undoChange } = await import("../src/history");
const { notices, notify, dismissNotice, clearNotices } = await import("../src/notify");
const { attributesText, toTsv } = await import("../src/clipboard");
const { buildReport, logError, setHostInfo } = await import("../src/diagnostics");
const { createWorkspace } = await import("../src/store");
const { duplicateNode, findNode, moveToEnd, removeNode, updateNode } = await import("../src/project");

const examples = join(import.meta.dirname, "..", "..", "contracts", "examples");
const catalog = JSON.parse(readFileSync(join(examples, "catalog.minimal.json"), "utf8")) as DataSetCatalog;
const doc = JSON.parse(readFileSync(join(examples, "project.example.json"), "utf8")) as ProjectDocument;

function workspace() {
  const ws = createWorkspace({ transport: { kind: "local", offline: false } as never, catalog, projectId: "p1", revision: 3, doc });
  attachHistory(ws);
  return ws;
}

describe("undo history", () => {
  it("undoes and redoes project changes but keeps the current map view", () => {
    const ws = workspace();
    change(ws, "Remove Roads", (d) => ({ ...d, layerTree: removeNode(d.layerTree, "l-roads") }));
    expect(findNode(ws.getState().doc.layerTree, "l-roads")).toBeUndefined();
    // Panning afterwards is not an undo step and survives the undo.
    ws.getState().update((d) => ({ ...d, views: [{ ...d.views[0], center: [1, 2], zoom: 9 }] as typeof d.views }));
    expect(undo(ws)).toBe("Remove Roads");
    expect(findNode(ws.getState().doc.layerTree, "l-roads")).toBeDefined();
    expect(ws.getState().doc.views[0]?.center).toEqual([1, 2]);
    expect(redo(ws)).toBe("Remove Roads");
    expect(findNode(ws.getState().doc.layerTree, "l-roads")).toBeUndefined();
    expect(redo(ws)).toBeNull();
  });

  it("merges rapid changes of the same kind into one step", () => {
    const ws = workspace();
    for (const o of [0.9, 0.8, 0.7]) ws.getState().setTree((t) => updateNode(t, "l-buildings", { opacity: o }));
    expect(undo(ws)).toBe("Layer change");
    expect(undo(ws)).toBeNull();
    expect((findNode(ws.getState().doc.layerTree, "l-buildings") as { opacity: number }).opacity).toBe((findNode(doc.layerTree, "l-buildings") as { opacity: number }).opacity);
  });

  it("an Undo button only undoes its own change", () => {
    const ws = workspace();
    const token = change(ws, "Remove Roads", (d) => ({ ...d, layerTree: removeNode(d.layerTree, "l-roads") }));
    change(ws, "Basemap change", (d) => ({ ...d, basemap: "satellite" }));
    clearNotices();
    expect(undoChange(ws, token)).toBe(false);
    expect(notices.get()[0]?.tone).toBe("error");
    expect(findNode(ws.getState().doc.layerTree, "l-roads")).toBeUndefined();
    undo(ws);
    expect(undoChange(ws, token)).toBe(true);
    expect(findNode(ws.getState().doc.layerTree, "l-roads")).toBeDefined();
  });

  it("records nothing for read-only workspaces", () => {
    const ws = createWorkspace({ transport: {} as never, catalog, projectId: "p", revision: 1, doc, readOnly: true });
    attachHistory(ws);
    ws.getState().update((d) => ({ ...d, basemap: "none" }));
    expect(undo(ws)).toBeNull();
  });
});

describe("notices", () => {
  it("keeps at most three and replaces a repeated message", () => {
    clearNotices();
    notify("a");
    notify("b");
    notify("a");
    expect(notices.get().map((n) => n.text)).toEqual(["b", "a"]);
    notify("c");
    notify("d");
    expect(notices.get().map((n) => n.text)).toEqual(["a", "c", "d"]);
    dismissNotice(notices.get()[0]?.id ?? 0);
    expect(notices.get()).toHaveLength(2);
  });
  it("stays longer when it has an action or reports an error", () => {
    clearNotices();
    notify("plain");
    notify("undoable", { action: { label: "Undo", run: () => undefined } });
    notify("failed", { tone: "error" });
    const [plain, undoable, failed] = notices.get();
    expect(undoable?.ms ?? 0).toBeGreaterThan(plain?.ms ?? 0);
    expect(failed?.ms ?? 0).toBeGreaterThan(undoable?.ms ?? 0);
  });
});

describe("copy formats", () => {
  it("writes tab-separated rows that paste as spreadsheet cells", () => {
    expect(toTsv(["fid", "name"], [[1, "Oude\tKerk"], [2, null], [3, "two\nlines"]])).toBe("fid\tname\n1\tOude Kerk\n2\t\n3\ttwo lines");
  });
  it("lists attributes without empty values or tile ids", () => {
    expect(attributesText({ name: "Markt", height: 12, mvt_id: 7, empty: "", none: null })).toBe("name\tMarkt\nheight\t12");
  });
});

describe("layer tree helpers", () => {
  it("duplicates a group with new ids just above the original", () => {
    const { tree, copyId } = duplicateNode(doc.layerTree, "g-base");
    const i = tree.findIndex((n) => n.id === copyId);
    expect(tree[i + 1]?.id).toBe("g-base");
    const copy = findNode(tree, copyId as string);
    expect(copy?.name).toMatch(/\(copy\)$/);
    const ids = JSON.stringify(tree).match(/"id":"[^"]+"/g) ?? [];
    expect(new Set(ids).size).toBe(ids.length);
  });
  it("moves a layer to the top and bottom of its group", () => {
    const top = moveToEnd(doc.layerTree, "lyr-wms-1", "top");
    expect(top[0]?.id).toBe("lyr-wms-1");
    const bottom = moveToEnd(top, "lyr-wms-1", "bottom");
    expect(bottom.at(-1)?.id).toBe("lyr-wms-1");
  });
});

describe("problem report", () => {
  it("describes the app and the errors without names or coordinates", () => {
    setHostInfo({ host: "desktop", version: "9.9.9", platform: "Windows", details: { WebView: "140.0" } });
    logError("Layers", new Error("boom"));
    const ws = workspace();
    const text = buildReport({ description: "It broke", details: true, ws });
    expect(text).toContain("Solvor GIS 9.9.9 (desktop, Windows)");
    expect(text).toContain("WebView: 140.0");
    expect(text).toContain("Layers: boom");
    expect(text).toContain("It broke");
    expect(text).not.toContain(doc.name);
    const c = doc.views[0]?.center as number[];
    expect(text).not.toContain(String(c[0]));
    expect(buildReport({ description: "x", details: false })).not.toContain("Recent errors");
  });
});
