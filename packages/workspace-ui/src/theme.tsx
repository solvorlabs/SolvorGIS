/**
 * Light / Dark / System theme. A per-device display preference (not part of any project):
 * stored in localStorage and applied as `data-theme` on the root element. "System" removes the
 * attribute, so the CSS follows `prefers-color-scheme`, including later changes of the OS setting.
 */
import { useSyncExternalStore } from "react";

export type ThemePref = "system" | "light" | "dark";

const KEY = "solvor.theme";
const listeners = new Set<() => void>();

function read(): ThemePref {
  try {
    const v = globalThis.localStorage?.getItem(KEY);
    return v === "light" || v === "dark" ? v : "system";
  } catch {
    return "system";
  }
}

let current: ThemePref = read();

function apply(pref: ThemePref) {
  const root = globalThis.document?.documentElement;
  if (!root) return;
  if (pref === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", pref);
}

/** Apply the stored preference (called once when the package loads, before the first render). */
export function applyStoredTheme(): void {
  current = read();
  apply(current);
}

export function getThemePref(): ThemePref {
  return current;
}

export function setThemePref(pref: ThemePref): void {
  current = pref;
  try {
    if (pref === "system") globalThis.localStorage?.removeItem(KEY);
    else globalThis.localStorage?.setItem(KEY, pref);
  } catch {
    // Storage unavailable (private mode): the choice lasts for this session.
  }
  apply(pref);
  for (const l of listeners) l();
}

export function useThemePref(): ThemePref {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => current,
    () => "system",
  );
}

export const THEME_LABEL: Record<ThemePref, string> = { system: "System", light: "Light", dark: "Dark" };

/** Compact theme selector for top bars. */
export function ThemeSelect() {
  const pref = useThemePref();
  return (
    <select className="theme-select" aria-label="Theme" title="Theme" value={pref} data-testid="theme-select" onChange={(e) => setThemePref(e.target.value as ThemePref)}>
      {(Object.keys(THEME_LABEL) as ThemePref[]).map((k) => (
        <option key={k} value={k}>
          {k === "system" ? "Theme: System" : `Theme: ${THEME_LABEL[k]}`}
        </option>
      ))}
    </select>
  );
}
