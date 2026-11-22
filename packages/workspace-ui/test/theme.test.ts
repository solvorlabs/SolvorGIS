import { beforeEach, describe, expect, it } from "vitest";
import { applyStoredTheme, getThemePref, setThemePref } from "../src/theme";

// Minimal stand-ins for the browser objects the theme module touches (no DOM environment here).
const attrs = new Map<string, string>();
const store = new Map<string, string>();
Object.assign(globalThis, {
  document: { documentElement: { setAttribute: (k: string, v: string) => attrs.set(k, v), removeAttribute: (k: string) => attrs.delete(k) } },
  localStorage: { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => store.set(k, v), removeItem: (k: string) => store.delete(k) },
});

describe("theme preference", () => {
  beforeEach(() => {
    attrs.clear();
    store.clear();
  });

  it("defaults to System: no data-theme, so the CSS follows the OS", () => {
    applyStoredTheme();
    expect(getThemePref()).toBe("system");
    expect(attrs.has("data-theme")).toBe(false);
  });

  it("stores Light and Dark and applies them to the root element", () => {
    setThemePref("dark");
    expect(attrs.get("data-theme")).toBe("dark");
    expect(store.get("solvor.theme")).toBe("dark");
    setThemePref("light");
    expect(attrs.get("data-theme")).toBe("light");
    attrs.clear();
    applyStoredTheme(); // next start-up
    expect(getThemePref()).toBe("light");
    expect(attrs.get("data-theme")).toBe("light");
  });

  it("System clears the stored choice", () => {
    setThemePref("dark");
    setThemePref("system");
    expect(store.has("solvor.theme")).toBe(false);
    expect(attrs.has("data-theme")).toBe(false);
  });

  it("ignores an unknown stored value", () => {
    store.set("solvor.theme", "sepia");
    applyStoredTheme();
    expect(getThemePref()).toBe("system");
  });
});
