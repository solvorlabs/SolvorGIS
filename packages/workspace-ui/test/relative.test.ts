import { describe, expect, it } from "vitest";
import { relativeTime } from "../src/relative";

describe("relativeTime", () => {
  const now = Date.parse("2026-11-22T12:00:00Z");
  const fmt = (u: Intl.RelativeTimeFormatUnit, v: number) => new Intl.RelativeTimeFormat(undefined, { numeric: "auto" }).format(v, u);
  it("says just now under a minute", () => expect(relativeTime("2026-11-22T11:59:30Z", now)).toBe("just now"));
  it("picks the largest whole unit", () => {
    expect(relativeTime("2026-11-22T10:00:00Z", now)).toBe(fmt("hour", -2));
    expect(relativeTime("2026-11-21T12:00:00Z", now)).toBe(fmt("day", -1));
    expect(relativeTime("2026-10-01T12:00:00Z", now)).toBe(fmt("month", -2));
  });
  it("returns nothing for an invalid date", () => expect(relativeTime("not a date", now)).toBe(""));
});
