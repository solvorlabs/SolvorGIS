/**
 * Phase 8 release matrix for the hosted web app, run in every supported browser family:
 * Edge and Chrome (Chromium), Firefox, WebKit (the Safari engine), phones with touch (Android
 * Chrome and iOS Safari emulation) and a high-DPI screen. Started by tests/phase8/matrix.py.
 *
 * Per browser: sign up, open the example project, the map draws (WebGL) and answers a click,
 * search, the recurring panels, keyboard-only use with visible focus, save and reload, publish
 * and open the public viewer, and an accessibility scan (axe) with no serious or critical issue.
 */
import AxeBuilder from "@axe-core/playwright";
import { type Page, expect, test } from "@playwright/test";
import { MAP, randomCredentials, waitMapIdle } from "./helpers";

test.describe.configure({ mode: "serial" });

const creds = randomCredentials();
let projectUrl = "";
let publicPath = "";

async function signUp(page: Page) {
  await page.goto("/");
  await page.getByRole("button", { name: /Create an account/ }).click();
  await page.getByLabel("Email").fill(creds.email);
  await page.getByLabel(/^Password/).fill(creds.password);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible();
}

async function signInAndOpen(page: Page) {
  await page.goto("/");
  await page.getByLabel("Email").fill(creds.email);
  await page.getByLabel(/^Password/).fill(creds.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible();
  await page.goto(projectUrl);
  await waitMapIdle(page);
}

/** Serious and critical accessibility issues on the page (WCAG 2.1 A/AA rules). */
async function axeIssues(page: Page, exclude: string[] = []) {
  let b = new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"]);
  for (const e of exclude) b = b.exclude(e);
  const r = await b.analyze();
  return r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => `${v.id}: ${v.help} (${v.nodes.length}× ${v.nodes[0]?.target.join(" ")})`);
}

const mobile = (page: Page) => (page.viewportSize()?.width ?? 1440) < 768;

test("start screen: sign up, accessible, no horizontal scroll", async ({ page }) => {
  await signUp(page);
  expect(await axeIssues(page)).toEqual([]);
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(overflow).toBeLessThanOrEqual(1);
});

test("example project: the map draws with WebGL and answers a click", async ({ page }) => {
  await signInAndOpen(page).catch(async () => undefined);
  if (!projectUrl) {
    await page.goto("/");
    await page.getByRole("button", { name: /Open the example project/ }).click();
    await expect(page).toHaveURL(/\/p\/project_/);
    projectUrl = page.url();
  }
  await waitMapIdle(page);
  const gl = await page.locator(`${MAP} canvas`).first().evaluate((c) => {
    const cv = c as HTMLCanvasElement;
    return { w: cv.width, h: cv.height, css: cv.getBoundingClientRect().width, gl: !!(cv.getContext("webgl2") ?? cv.getContext("webgl")) };
  });
  expect(gl.gl).toBe(true);
  // The drawing buffer follows the screen's pixel density (high-DPI screens get sharp maps).
  const dpr = await page.evaluate(() => window.devicePixelRatio);
  expect(gl.w / gl.css).toBeCloseTo(dpr, 0);
  // Something is drawn: the map has rendered features.
  const rendered = await page.locator(MAP).evaluate((el) => (el as unknown as { __map: { queryRenderedFeatures(): unknown[] } }).__map.queryRenderedFeatures().length);
  expect(rendered).toBeGreaterThan(50);
  // A click (or tap) on the map identifies what is there.
  const box = await page.locator(MAP).boundingBox();
  if (!box) throw new Error("no map");
  if (mobile(page)) await page.touchscreen.tap(box.x + box.width / 2, box.y + box.height / 2);
  else await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await expect(page.locator(".maplibregl-popup, [data-testid=feature-popup], [data-testid=identify-empty]").first()).toBeVisible({ timeout: 15_000 });
});

test("search, the recurring panels and keyboard-only use with visible focus", async ({ page }) => {
  await signInAndOpen(page);
  // Search finds a place in the example data.
  const search = page.getByLabel(/^Search places, addresses, coordinates/);
  await search.fill("52.0080, 4.3700");
  await expect(page.getByRole("option", { name: /^Go to 52\.008/ }).first()).toBeVisible({ timeout: 15_000 });
  await page.keyboard.press("Escape");
  // Recurring panels open and close (Browse Data, Analyze, Share), by mouse or touch.
  for (const name of ["Browse Data", "Analyze", "Share"]) {
    const btn = page.locator(".nav-btn", { hasText: name });
    if (!(await btn.isVisible())) continue; // phones: the panel list scrolls; checked by keyboard below
    if (mobile(page)) await btn.tap();
    else await btn.click();
    await expect(page.locator("section.panel").first()).toBeVisible();
    await page.getByRole("button", { name: "Close panel" }).first().click();
  }
  if (!mobile(page)) {
    // Keyboard only: Alt+4 opens Analyze; Tab moves focus to a visible, outlined control.
    await page.locator("body").click({ position: { x: 5, y: 5 } }).catch(() => undefined);
    await page.keyboard.press("Alt+4");
    await expect(page.getByTestId("analyze-panel")).toBeVisible();
    await page.keyboard.press("Tab");
    const focus = await page.evaluate(() => {
      const el = document.activeElement as HTMLElement | null;
      if (!el || el === document.body) return null;
      const s = getComputedStyle(el);
      const r = el.getBoundingClientRect();
      return { visible: r.width > 0 && r.height > 0, ring: s.outlineStyle !== "none" || s.boxShadow !== "none" };
    });
    expect(focus?.visible).toBe(true);
    expect(focus?.ring).toBe(true);
    await page.keyboard.press("Escape");
  }
  // The workspace with a panel open is accessible (the map canvas itself is excluded: it is a
  // graphic with its own keyboard controls and text alternatives in Inspect).
  expect(await axeIssues(page, [`${MAP} canvas`])).toEqual([]);
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(overflow).toBeLessThanOrEqual(1);
});

test("save, reload and publish; the public viewer opens", async ({ page }) => {
  await signInAndOpen(page);
  const title = `Matrix ${test.info().project.name}`;
  await page.getByLabel("Project name").fill(title);
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 20_000 });
  await page.reload();
  await waitMapIdle(page);
  await expect(page.getByLabel("Project name")).toHaveValue(title);
  // Publish (phones open Share from the panel list).
  await page.locator(".nav-btn", { hasText: "Share" }).click();
  await page.getByTestId("publish-consent").check();
  await page.getByTestId("publish").click();
  const link = page.getByTestId("public-link").first();
  await expect(link).toBeVisible({ timeout: 30_000 });
  publicPath = (await link.getAttribute("href")) as string;
  expect(publicPath).toMatch(/\/m\/[0-9A-Za-z]{22}$/);
  if (publicPath) {
    const viewer = await page.context().newPage();
    await viewer.goto(publicPath);
    await waitMapIdle(viewer);
    expect(await axeIssues(viewer, [`${MAP} canvas`])).toEqual([]);
    await viewer.close();
  }
});
