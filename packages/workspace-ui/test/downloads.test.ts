import { afterEach, describe, expect, it, vi } from "vitest";
import { allDownloads, cancelDownload, coverage, downloadFor, elapsedText, resetDownloads, startDownload } from "../src/downloads";
import { fetchOsm, type OsmStatus } from "../src/online";
import type { Workspace } from "../src/store";

const ws = {} as Workspace;
const tick = () => new Promise((r) => setTimeout(r, 0));

afterEach(() => {
  resetDownloads();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("downloads", () => {
  it("runs one download per key and keeps the outcome", async () => {
    let release: () => void = () => undefined;
    const run = vi.fn(() => new Promise<{ text: string }>((res) => (release = () => res({ text: "Added Roads: 12 features." }))));
    const a = startDownload(ws, { key: "osm:roads", label: "Roads", text: "Asking…", run });
    const b = startDownload(ws, { key: "osm:roads", label: "Roads", text: "Asking…", run });
    expect(b.id).toBe(a.id);
    await tick();
    expect(run).toHaveBeenCalledTimes(1);
    expect(downloadFor(ws, "osm:roads")?.stage).toBe("working");
    release();
    await tick();
    expect(downloadFor(ws, "osm:roads")).toMatchObject({ stage: "done", result: "Added Roads: 12 features." });
  });

  it("queues downloads that share a queue and says where they are in line", async () => {
    const order: string[] = [];
    let release: () => void = () => undefined;
    startDownload(ws, { key: "a", label: "A", queue: "osm", text: "Asking…", run: () => new Promise((res) => (release = () => (order.push("a"), res({ text: "a" })))) });
    startDownload(ws, { key: "b", label: "B", queue: "osm", text: "Asking…", run: async () => (order.push("b"), { text: "b" }) });
    await tick();
    expect(downloadFor(ws, "b")).toMatchObject({ stage: "queued" });
    expect(downloadFor(ws, "b")?.text).toMatch(/next in line/);
    release();
    await tick();
    await tick();
    expect(order).toEqual(["a", "b"]);
    expect(downloadFor(ws, "b")?.stage).toBe("done");
  });

  it("cancels a queued download before it starts, and reports failures in words", async () => {
    let release: () => void = () => undefined;
    startDownload(ws, { key: "a", label: "A", queue: "q", text: "…", run: () => new Promise((res) => (release = () => res({ text: "a" }))) });
    const run = vi.fn(async () => ({ text: "b" }));
    const b = startDownload(ws, { key: "b", label: "B", queue: "q", cancellable: true, text: "…", run });
    cancelDownload(b.id);
    release();
    await tick();
    await tick();
    expect(run).not.toHaveBeenCalled();
    expect(downloadFor(ws, "b")?.stage).toBe("cancelled");
    startDownload(ws, { key: "c", label: "C", text: "…", run: async () => Promise.reject(new Error("the server said no")) });
    await tick();
    expect(downloadFor(ws, "c")).toMatchObject({ stage: "failed", result: "The server said no" });
    expect(allDownloads().length).toBe(3);
  });

  it("measures how much of the view a layer covers, and words elapsed time", () => {
    expect(coverage([0, 0, 2, 2], [0, 0, 2, 2])).toBe(1);
    expect(coverage([0, 0, 2, 2], [1, 0, 3, 2])).toBe(0.5);
    expect(coverage([0, 0, 2, 2], [5, 5, 6, 6])).toBe(0);
    expect(elapsedText(8)).toBe("8 s");
    expect(elapsedText(65)).toBe("1 min 5 s");
  });
});

describe("OpenStreetMap requests", () => {
  it("reports each try and each wait after a busy reply", async () => {
    vi.useFakeTimers();
    const replies = [new Response("", { status: 429 }), new Response(JSON.stringify({ elements: [{ type: "node", id: 1 }] }), { status: 200 })];
    vi.stubGlobal("fetch", vi.fn(async () => replies.shift()));
    const seen: OsmStatus[] = [];
    const p = fetchOsm("[out:json];", (s) => seen.push(s));
    await vi.advanceTimersByTimeAsync(2500);
    const els = await p;
    expect(els).toHaveLength(1);
    expect(seen.map((s) => `${s.stage}${s.attempt}/${s.of}`)).toEqual(["asking1/6", "busy1/6", "asking2/6"]);
    expect(seen[1]?.waitS).toBe(2);
  });

  it("gives up with advice after the last try", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("fetch", vi.fn(async () => new Response("", { status: 429 })));
    const p = fetchOsm("[out:json];").catch((e: Error) => e.message);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(await p).toMatch(/didn't answer after 6 tries .*Try again in a minute, or zoom in/);
  });
});
