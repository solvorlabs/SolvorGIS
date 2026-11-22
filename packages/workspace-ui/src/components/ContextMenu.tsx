/**
 * Right-click menus. Any part of the UI calls `openMenu(event, items)`; one host draws the menu.
 * Keyboard: the Menu key or Shift+F10 opens it on the focused element, arrows move, Enter
 * chooses, Escape closes and returns focus.
 */
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { extStore } from "../extstore";

export interface MenuItem {
  label: string;
  run?: () => void;
  /** Shortcut or short detail shown on the right. */
  hint?: string;
  disabled?: boolean;
  danger?: boolean;
  /** Draw a divider above this item. */
  divider?: boolean;
}

interface MenuState {
  x: number;
  y: number;
  label: string;
  /** Non-interactive first line (e.g. the clicked coordinates). */
  title?: string;
  items: MenuItem[];
  restore: Element | null;
}

const menu = extStore<MenuState | null>(null);

type PointerLike = { clientX: number; clientY: number; target?: EventTarget | null; preventDefault?: () => void };

/** Where to open: the pointer, or for keyboard-opened menus (no pointer position) the element. */
export function menuPoint(e: PointerLike): { x: number; y: number } {
  if (e.clientX || e.clientY) return { x: e.clientX, y: e.clientY };
  const el = e.target instanceof Element ? e.target : null;
  const r = el?.getBoundingClientRect();
  return r ? { x: r.left + Math.min(24, r.width / 2), y: r.top + Math.min(r.height, 28) } : { x: 40, y: 40 };
}

export function openMenu(at: PointerLike | { x: number; y: number }, items: MenuItem[], opts: { label: string; title?: string }): void {
  if ("preventDefault" in at && at.preventDefault) at.preventDefault();
  const p = "x" in at ? at : menuPoint(at);
  if (!items.length) return;
  menu.set({ x: p.x, y: p.y, label: opts.label, title: opts.title, items, restore: document.activeElement });
}

export function closeMenu(): void {
  const m = menu.get();
  if (!m) return;
  menu.set(null);
  (m.restore as HTMLElement | null)?.focus?.({ preventScroll: true });
}

export function ContextMenuHost() {
  const m = menu.use();
  if (!m) return null;
  return <Menu key={`${m.x},${m.y},${m.label}`} m={m} />;
}

function Menu({ m }: { m: MenuState }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: m.x, top: m.y, ready: false });

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const left = m.x + w + 8 > window.innerWidth ? Math.max(8, m.x - w) : m.x;
    const top = m.y + h + 8 > window.innerHeight ? Math.max(8, m.y - h) : m.y;
    setPos({ left, top, ready: true });
  }, [m]);

  // Focus the first item once the menu is visible (a hidden element cannot take focus).
  useEffect(() => {
    if (pos.ready) ref.current?.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus({ preventScroll: true });
  }, [pos.ready]);

  useEffect(() => {
    const away = (e: Event) => {
      if (ref.current && e.target instanceof Node && ref.current.contains(e.target)) return;
      menu.set(null);
    };
    const onKey = (e: KeyboardEvent) => {
      const el = ref.current;
      if (!el) return;
      const items = [...el.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
      const i = items.indexOf(document.activeElement as HTMLButtonElement);
      const go = (k: number) => items[(k + items.length) % items.length]?.focus();
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopImmediatePropagation();
        closeMenu();
      } else if (e.key === "Tab") {
        e.preventDefault();
        closeMenu();
      } else if (e.key === "ArrowDown") {
        e.preventDefault();
        go(i + 1);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        go(i < 0 ? items.length - 1 : i - 1);
      } else if (e.key === "Home") {
        e.preventDefault();
        go(0);
      } else if (e.key === "End") {
        e.preventDefault();
        go(items.length - 1);
      } else if (e.key.length === 1 && /\S/.test(e.key)) {
        // Type-ahead: the next item starting with the letter.
        const k = e.key.toLowerCase();
        const order = [...items.slice(i + 1), ...items.slice(0, i + 1)];
        order.find((b) => b.textContent?.trim().toLowerCase().startsWith(k))?.focus();
      }
    };
    const close = () => menu.set(null);
    document.addEventListener("pointerdown", away, true);
    document.addEventListener("contextmenu", away, true);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    document.addEventListener("scroll", close, true);
    return () => {
      document.removeEventListener("pointerdown", away, true);
      document.removeEventListener("contextmenu", away, true);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
      document.removeEventListener("scroll", close, true);
    };
  }, []);

  return (
    <div
      ref={ref}
      className="context-menu"
      role="menu"
      aria-label={m.label}
      data-testid="context-menu"
      style={{ left: pos.left, top: pos.top, visibility: pos.ready ? "visible" : "hidden" }}
      onContextMenu={(e) => e.preventDefault()}
    >
      {m.title && (
        <div className="context-title" role="presentation">
          {m.title}
        </div>
      )}
      {m.items.map((it, k) => (
        <div key={`${it.label}-${k}`} role="none" className={it.divider && k > 0 ? "context-divider" : undefined}>
          <button
            type="button"
            role="menuitem"
            data-tip=""
            className={`context-item ${it.danger ? "danger" : ""}`}
            disabled={it.disabled}
            onClick={() => {
              closeMenu();
              it.run?.();
            }}
          >
            <span>{it.label}</span>
            {it.hint && <span className="context-hint">{it.hint}</span>}
          </button>
        </div>
      ))}
    </div>
  );
}
