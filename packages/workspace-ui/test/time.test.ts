import { describe, expect, it } from "vitest";
import { contains, currentFrame, frames, normalizeTime, overlaps, rangeOf, timeFilter } from "../src/time";
import type { DatasetRecord } from "../src/data";

// The same cases as rust/workspace-data/src/time.rs: both sides must agree on frame bounds.
describe("UTC time model (TIME-01)", () => {
  it("normalises offsets and dates", () => {
    expect(normalizeTime("2025-06-13T12:20:31+02:00")).toBe("2025-06-13T10:20:31Z");
    expect(normalizeTime("2025-06-13T10:20:31.024Z")).toBe("2025-06-13T10:20:31Z");
    expect(normalizeTime("2025-06-13")).toBe("2025-06-13T00:00:00Z");
    expect(normalizeTime("20250613")).toBe("2025-06-13T00:00:00Z");
    expect(normalizeTime("June")).toBeNull();
  });

  it("uses half-open frame bounds", () => {
    const i = { start: "2025-06-01T00:00:00Z", end: "2025-06-02T00:00:00Z" };
    expect(contains(i, "2025-06-01T00:00:00Z")).toBe(true);
    expect(contains(i, "2025-06-01T23:59:59Z")).toBe(true);
    expect(contains(i, "2025-06-02T00:00:00Z")).toBe(false);
    expect(contains(i, "2025-05-31T23:59:59Z")).toBe(false);
    expect(overlaps(i, "2025-05-31T00:00:00Z", "2025-06-01T00:00:00Z")).toBe(false);
    expect(overlaps(i, "2025-05-31T12:00:00Z", "2025-06-01T00:00:01Z")).toBe(true);
    expect(timeFilter(i, { field: "time", product: "observation" })).toBe(`"time" >= '2025-06-01T00:00:00Z' AND "time" < '2025-06-02T00:00:00Z'`);
    expect(timeFilter(i, { field: "time", endField: "time_end", product: "observation" })).toBe(`"time" < '2025-06-02T00:00:00Z' AND "time_end" > '2025-06-01T00:00:00Z'`);
  });

  it("builds calendar frames", () => {
    const d = frames("2025-06-13T10:00:00Z", "2025-06-16T00:00:00Z", "day");
    expect(d).toHaveLength(3);
    expect(d[0]?.start).toBe("2025-06-13T00:00:00Z");
    expect(d[2]?.end).toBe("2025-06-16T00:00:00Z");
    expect(frames("2025-01-15", "2025-04-01", "month").map((f) => f.start.slice(0, 7))).toEqual(["2025-01", "2025-02", "2025-03"]);
    expect(frames("2025-06-13", "2025-06-20", "week")[0]?.start).toBe("2025-06-09T00:00:00Z");
    expect(frames("2025-06-02", "2025-06-01", "day")).toEqual([]);
  });

  it("picks the current frame and the overall range", () => {
    expect(currentFrame({ start: "2025-06-01", end: "2025-06-30", step: "day", frame: 12, enabled: true })?.start).toBe("2025-06-13T00:00:00Z");
    expect(currentFrame({ start: "2025-06-01", end: "2025-06-30", step: "day", frame: 12, enabled: false })).toBeNull();
    const ds = (start: string, end?: string) => ({ time: { start, end, product: "imagery" } }) as unknown as DatasetRecord;
    expect(rangeOf([ds("2025-06-13T10:20:31Z"), ds("2025-08-22T10:16:35Z")])).toEqual({ start: "2025-06-13T10:20:31Z", end: "2025-08-22T10:16:35Z" });
    expect(rangeOf([])).toBeNull();
  });
});
