import { afterEach, describe, expect, it, vi } from "vitest";
import { TileRangeSource } from "../src/tileRanges";

function mockArchive() {
  const bytes = Uint8Array.from({ length: 100 }, (_, index) => index);
  return vi.spyOn(globalThis, "fetch").mockImplementation(async (_url, init) => {
    const range = new Headers(init?.headers).get("range");
    if (!range) throw new Error("Expected a byte range");
    const [start, end] = range.slice("bytes=".length).split("-").map(Number);
    return new Response(bytes.slice(start, end === undefined ? undefined : end + 1), { status: 206, headers: { etag: '"v1"' } });
  });
}

afterEach(() => vi.restoreAllMocks());

describe("hosted archive ranges", () => {
  it("combines adjacent reads and delivers only their requested bytes", async () => {
    const fetch = mockArchive();
    const source = new TileRangeSource("https://example.test/data/set/v1/tiles.pmtiles");
    const [second, separated, first] = await Promise.all([
      source.getBytes(8, 2, undefined, '"v1"'),
      source.getBytes(15, 3, undefined, '"v1"'),
      source.getBytes(5, 3, undefined, '"v1"'),
    ]);
    expect(fetch.mock.calls.map(([, init]) => new Headers(init?.headers).get("range"))).toEqual(["bytes=5-9", "bytes=15-17"]);
    expect([...new Uint8Array(first.data)]).toEqual([5, 6, 7]);
    expect([...new Uint8Array(second.data)]).toEqual([8, 9]);
    expect([...new Uint8Array(separated.data)]).toEqual([15, 16, 17]);
    expect(second.etag).toBe('"v1"');
  });

  it("preserves a neighbouring read when another is cancelled during fetch", async () => {
    const source = new TileRangeSource("https://example.test/data/set/v1/tiles.pmtiles");
    const request = new AbortController();
    vi.spyOn(globalThis, "fetch").mockImplementation(async (_url, init) => {
      request.abort();
      expect(init?.signal?.aborted).toBe(false);
      return new Response(new Uint8Array([42, 43]), { status: 206, headers: { etag: '"v1"' } });
    });
    const results = await Promise.allSettled([
      source.getBytes(42, 1, request.signal, '"v1"'),
      source.getBytes(43, 1, undefined, '"v1"'),
    ]);
    expect(results[0]).toEqual({ status: "rejected", reason: request.signal.reason });
    expect(results[1]?.status).toBe("fulfilled");
    if (results[1]?.status === "fulfilled") expect([...new Uint8Array(results[1].value.data)]).toEqual([43]);
  });
});
