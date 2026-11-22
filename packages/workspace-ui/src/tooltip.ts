/**
 * One tooltip for the whole app: any button, role="button" control, link, or element with
 * `data-tip`. The text comes from `data-tip`, then the element's `title` (moved aside so the
 * slow native tooltip does not also appear), then its accessible name. `aria-keyshortcuts`
 * adds the shortcut. `data-tip=""` opts an element out.
 *
 * Hover shows it after a short delay (at once while moving between controls); keyboard focus
 * shows it immediately. Escape, a click, scrolling or leaving hides it. Touch never shows it.
 */

const SELECTOR = 'button, [role="button"], a[href], summary, [data-tip]';
const DELAY_MS = 450;
const WARM_MS = 400;

let tip: HTMLDivElement | null = null;
let current: HTMLElement | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;
let lastHidden = 0;
let installed = false;
const OFF_KEY = "solvor.tooltips.off";

/** The Settings choice "Show tooltips on buttons" (kept on this device). */
export function tooltipsEnabled(): boolean {
  try {
    return globalThis.localStorage?.getItem(OFF_KEY) !== "1";
  } catch {
    return true;
  }
}

export function setTooltipsEnabled(on: boolean): void {
  try {
    if (on) globalThis.localStorage?.removeItem(OFF_KEY);
    else globalThis.localStorage?.setItem(OFF_KEY, "1");
  } catch {
    // Storage unavailable: the choice lasts until the page is reloaded.
  }
  if (!on) hide();
}

function textOf(el: HTMLElement): { text: string; keys: string | null; described: boolean } | null {
  if (el.dataset.tip === "") return null;
  const title = el.getAttribute("title");
  if (title) {
    el.dataset.tipTitle = title;
    el.removeAttribute("title");
  }
  const label = el.getAttribute("aria-label")?.trim() || (el.textContent ?? "").replace(/\s+/g, " ").trim();
  let text = el.dataset.tip?.trim() || el.dataset.tipTitle?.trim() || label;
  if (!text) return null;
  if (text.length > 120) text = `${text.slice(0, 117)}…`;
  return { text, keys: el.getAttribute("aria-keyshortcuts"), described: text !== label };
}

function element(): HTMLDivElement {
  if (tip) return tip;
  tip = document.createElement("div");
  tip.className = "solvor-tip";
  tip.id = "solvor-tip";
  tip.setAttribute("role", "tooltip");
  document.body.appendChild(tip);
  return tip;
}

function place(el: HTMLElement, t: HTMLDivElement) {
  const r = el.getBoundingClientRect();
  const w = t.offsetWidth;
  const h = t.offsetHeight;
  const gap = 8;
  // Vertical toolbars ask for the side (data-tip-side="right" on the element or a container),
  // so the tip does not cover the neighbouring control.
  if ((el.closest("[data-tip-side]") as HTMLElement | null)?.dataset.tipSide === "right") {
    const right = r.right + gap + w <= window.innerWidth - 4;
    t.style.left = `${Math.round(right ? r.right + gap : r.left - gap - w)}px`;
    t.style.top = `${Math.round(Math.max(4, Math.min(window.innerHeight - h - 4, r.top + r.height / 2 - h / 2)))}px`;
    t.dataset.side = right ? "right" : "left";
    return;
  }
  let top = r.top - h - gap;
  let below = false;
  if (top < 4) {
    top = r.bottom + gap;
    below = true;
  }
  const left = Math.max(4, Math.min(window.innerWidth - w - 4, r.left + r.width / 2 - w / 2));
  t.style.top = `${Math.round(top)}px`;
  t.style.left = `${Math.round(left)}px`;
  t.dataset.side = below ? "below" : "above";
}

function show(el: HTMLElement) {
  if (!tooltipsEnabled()) return;
  const info = textOf(el);
  if (!info || !el.isConnected) return;
  const t = element();
  t.textContent = info.text;
  if (info.keys) {
    const k = document.createElement("kbd");
    k.textContent = info.keys;
    t.appendChild(k);
  }
  t.classList.remove("show");
  t.style.visibility = "hidden";
  t.style.display = "block";
  place(el, t);
  t.style.visibility = "";
  t.classList.add("show");
  if (info.described) el.setAttribute("aria-describedby", t.id);
  current = el;
}

function hide() {
  if (timer) clearTimeout(timer);
  timer = null;
  if (current) {
    if (current.getAttribute("aria-describedby") === "solvor-tip") current.removeAttribute("aria-describedby");
    lastHidden = Date.now();
  }
  current = null;
  if (tip) {
    tip.classList.remove("show");
    tip.style.display = "none";
  }
}

function target(e: Event): HTMLElement | null {
  const t = e.target;
  return t instanceof Element ? (t.closest(SELECTOR) as HTMLElement | null) : null;
}

/** Attach the tooltip listeners once (idempotent; safe before the DOM has content). */
export function installTooltips(): void {
  if (installed || typeof document === "undefined") return;
  installed = true;
  document.addEventListener(
    "pointerover",
    (e) => {
      if ((e as PointerEvent).pointerType === "touch") return;
      const el = target(e);
      if (el === current) return;
      hide();
      if (!el) return;
      timer = setTimeout(() => show(el), Date.now() - lastHidden < WARM_MS ? 40 : DELAY_MS);
    },
    true,
  );
  document.addEventListener(
    "pointerout",
    (e) => {
      const to = (e as PointerEvent).relatedTarget;
      const el = target(e);
      if (!el) return;
      if (to instanceof Node && el.contains(to)) return;
      hide();
    },
    true,
  );
  document.addEventListener(
    "focusin",
    (e) => {
      const el = target(e);
      hide();
      if (el && el.matches(":focus-visible")) show(el);
    },
    true,
  );
  document.addEventListener("focusout", hide, true);
  document.addEventListener("pointerdown", hide, true);
  document.addEventListener("keydown", (e) => e.key === "Escape" && current && hide(), true);
  document.addEventListener("scroll", hide, true);
  window.addEventListener("resize", hide);
  window.addEventListener("blur", hide);
}
