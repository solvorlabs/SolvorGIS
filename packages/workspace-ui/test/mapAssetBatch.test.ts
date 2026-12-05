import { afterEach, expect, it, vi } from "vitest";
import { loadHostedAsset } from "../src/mapAssetBatch";

const origin = "https://example.test";
const batch = `${origin}/data-assets/set/v1`;
const first = "glyphs/Regular/0-255.pbf";
const second = "glyphs/Regular/256-511.pbf";
const fileUrl = (file: string) => `${origin}/data/set/v1/${file}`;

afterEach(() => vi.restoreAllMocks());

it("distributes the catalog bytes to sorted and deduplicated glyph requests", async () => {
  const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    expect(new URL(String(input)).searchParams.get("files")).toBe(`${first}\n${second}`);
    return new Response(new Uint8Array([1, 0, 0, 0, 7, 2, 0, 0, 0, 10, 11]));
  });
  const signal = new AbortController().signal;
  const glyphs = await Promise.all([
    loadHostedAsset(batch, fileUrl(second), second, signal),
    loadHostedAsset(batch, fileUrl(first), first, signal),
    loadHostedAsset(batch, fileUrl(second), second, signal),
  ]);
  expect(glyphs.map((data) => [...new Uint8Array(data)])).toEqual([[10, 11], [7], [10, 11]]);
  expect(glyphs[0]).not.toBe(glyphs[2]);
  expect(fetch).toHaveBeenCalledTimes(1);
});

it("reads individual glyphs if the batch endpoint is unavailable", async () => {
  const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    const url = String(input);
    if (url.startsWith(batch)) return new Response("not found", { status: 404 });
    return new Response(new Uint8Array([url === fileUrl(first) ? 1 : 2]));
  });
  const signal = new AbortController().signal;
  const glyphs = await Promise.all([
    loadHostedAsset(batch, fileUrl(first), first, signal),
    loadHostedAsset(batch, fileUrl(second), second, signal),
  ]);
  expect(glyphs.map((data) => [...new Uint8Array(data)])).toEqual([[1], [2]]);
  expect(fetch).toHaveBeenCalledTimes(3);
});
