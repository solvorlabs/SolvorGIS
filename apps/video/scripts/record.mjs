// Record the video's footage from the real web app (hosted API on 127.0.0.1:8787, example project).
//   node apps/video/scripts/record.mjs [--only=workspace,explore]
// Each scene is set up off camera, then recorded through the browser's screencast (JPEG frames with
// timestamps) and encoded to public/clips/<scene>.mp4 at 30 fps, held on its last frame until the
// scene's narration (src/timing.json) plus a short tail has passed. A drawn cursor and click rings
// make the actions easy to follow.
/* global document, addEventListener, requestAnimationFrame -- browser-side code passed to the page */
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const VIDEO = path.join(HERE, "..");
const ROOT = path.join(VIDEO, "..", "..");
const { chromium } = createRequire(path.join(ROOT, "package.json"))("@playwright/test");
const BASE = process.env.SOLVOR_WEB_URL ?? "http://127.0.0.1:8787";
const TIMING = JSON.parse(readFileSync(path.join(VIDEO, "src", "timing.json"), "utf8"));
const TAIL = 3.0; // seconds of picture after the narration ends (keep in sync with src/Showcase.tsx)
const OUT = path.join(VIDEO, "public", "clips");
const WORK = path.join(os.tmpdir(), "solvor-video-frames");
const STATE = path.join(WORK, "state.json");
const only = (process.argv.find((a) => a.startsWith("--only=")) ?? "").slice(7).split(",").filter(Boolean);
mkdirSync(OUT, { recursive: true });
mkdirSync(WORK, { recursive: true });

function ffmpegPath() {
  const store = path.join(ROOT, "node_modules", ".pnpm");
  const dir = readdirSync(store).find((d) => d.startsWith("@remotion+compositor-win32-x64-msvc@"));
  if (!dir) throw new Error("Remotion's ffmpeg is missing: pnpm install");
  return path.join(store, dir, "node_modules", "@remotion", "compositor-win32-x64-msvc", "ffmpeg.exe");
}
const FFMPEG = ffmpegPath();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const state = (() => { try { return JSON.parse(readFileSync(STATE, "utf8")); } catch { return {}; } })();
const saveState = () => writeFileSync(STATE, JSON.stringify(state, null, 1));

const browser = await chromium.launch({ channel: "msedge", args: ["--force-color-profile=srgb"] });
const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 }, deviceScaleFactor: 1, colorScheme: "light" });
await ctx.addInitScript(() => {
  localStorage.setItem("solvor.tour.hidden", "1");
  // Show the app as a person sees it: automated browsers get the offline test-session behaviour.
  Object.defineProperty(navigator, "webdriver", { get: () => false });
  const mk = () => {
    if (document.getElementById("__cur")) return;
    const c = document.createElement("div");
    c.id = "__cur";
    c.innerHTML = '<svg width="30" height="30" viewBox="0 0 24 24"><path d="M4 2.5l6.6 18.2 2.6-7.5 7.4-2.7z" fill="#111" stroke="#fff" stroke-width="1.6" stroke-linejoin="round"/></svg>';
    Object.assign(c.style, { position: "fixed", left: "0", top: "0", zIndex: "2147483647", pointerEvents: "none",
      transform: "translate(-200px,-200px)", filter: "drop-shadow(0 2px 3px rgba(0,0,0,.35))" });
    document.documentElement.appendChild(c);
    addEventListener("mousemove", (e) => { c.style.transform = `translate(${e.clientX - 4}px,${e.clientY - 3}px)`; }, true);
    addEventListener("mousedown", (e) => {
      const r = document.createElement("div");
      Object.assign(r.style, { position: "fixed", left: `${e.clientX - 20}px`, top: `${e.clientY - 20}px`, width: "40px", height: "40px",
        borderRadius: "50%", border: "3px solid #0e6e73", background: "rgba(14,110,115,.18)", zIndex: "2147483646",
        pointerEvents: "none", transition: "transform .5s ease-out, opacity .5s ease-out", opacity: "1" });
      document.documentElement.appendChild(r);
      requestAnimationFrame(() => requestAnimationFrame(() => { r.style.transform = "scale(1.9)"; r.style.opacity = "0"; }));
      setTimeout(() => r.remove(), 700);
    }, true);
  };
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", mk); else mk();
});
const page = await ctx.newPage();
let mouse = { x: 960, y: 540 };

// ---------------------------------------------------------------- helpers
async function moveTo(x, y, ms = 650) {
  const steps = Math.max(8, Math.round(ms / 16));
  const from = { ...mouse };
  for (let i = 1; i <= steps; i++) {
    const t = i / steps, e = t < 0.5 ? 2 * t * t : 1 - (-2 * t + 2) ** 2 / 2;
    await page.mouse.move(from.x + (x - from.x) * e, from.y + (y - from.y) * e);
    await sleep(ms / steps);
  }
  mouse = { x, y };
}
async function center(loc) {
  try {
    await loc.scrollIntoViewIfNeeded({ timeout: 10_000 });
  } catch {
    throw new Error(`not found or not visible: ${loc}`);
  }
  const b = await loc.boundingBox();
  if (!b) throw new Error(`not visible: ${loc}`);
  return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
}
async function click(loc, { pause = 350, ms = 650 } = {}) {
  const p = await center(loc);
  await moveTo(p.x, p.y, ms);
  await sleep(120);
  await page.mouse.down(); await sleep(70); await page.mouse.up();
  await sleep(pause);
}
async function type(loc, text, delay = 55) {
  await click(loc, { pause: 150 });
  await loc.fill("");
  await page.keyboard.type(text, { delay });
}
async function drag(a, b, ms = 900) {
  await moveTo(a.x, a.y, 500);
  await page.mouse.down();
  await moveTo(b.x, b.y, ms);
  await page.mouse.up();
}
const map = () => page.locator('[data-testid="map"]');
async function mapBox() { return await map().boundingBox(); }
async function idle(ms = 45_000) {
  await page.waitForFunction(() => {
    const m = document.querySelector('[data-testid="map"]')?.__map;
    return m && m.loaded() && m.areTilesLoaded() && !m.isMoving();
  }, null, { timeout: ms }).catch(() => undefined);
  await sleep(500);
}
async function view(center, zoom, extra = {}) {
  await map().evaluate((el, v) => el.__map.jumpTo(v), { center, zoom, bearing: 0, pitch: 0, ...extra });
  await idle();
}
async function fly(center, zoom, duration = 3000, extra = {}) {
  await map().evaluate((el, v) => el.__map.flyTo({ ...v, essential: true }), { center, zoom, duration, ...extra });
  await sleep(duration + 200);
  await idle(20_000);
}
const nav = (name) => page.locator(".nav-btn", { hasText: name }).first();
async function closePanels() {
  for (let i = 0; i < 3; i++) await page.getByRole("button", { name: "Close panel" }).first().click({ timeout: 800 }).catch(() => undefined);
}
async function dismissTips() {
  for (const b of await page.getByRole("button", { name: "Dismiss" }).all()) await b.click({ timeout: 800 }).catch(() => undefined);
}
async function ensureLayers() {
  if (!(await page.locator('[aria-label="Layers"]').isVisible().catch(() => false))) await nav("Layers").click();
  await sleep(400);
}
/** Turn a layer off (off camera), e.g. the imported world countries over the city scenes. */
async function hideLayer(match) {
  await ensureLayers();
  for (const li of await page.locator(`li[aria-label*="${match}" i]`).all()) {
    const box = li.locator('input[type="checkbox"]').first();
    if (await box.isChecked().catch(() => false)) await box.uncheck().catch(() => undefined);
  }
  await sleep(300);
}
async function openExample() {
  if (state.projectUrl) {
    await page.goto(state.projectUrl);
  } else {
    await page.goto(BASE);
    await page.getByRole("button", { name: /Open the example project/ }).click();
    await page.waitForURL(/\/p\/project_/);
    state.projectUrl = page.url(); saveState();
  }
  await idle();
  await dismissTips();
  await closePanels();
  // Results of earlier scenes stay in the project: keep each scene's map clean.
  for (const name of ["countries", "Buffer", "Population within", "Reachable", "Service area", "Isochrone"]) await hideLayer(name);
}
// A new account off camera (the example project is offered only before the first project exists).
async function newAccount() {
  await ctx.clearCookies();
  await page.goto(BASE);
  await page.getByRole("button", { name: /Create an account/ }).click();
  state.email = `maya${Date.now() % 100000}@example.test`;
  state.password = `Tour-${Math.random().toString(36).slice(2, 10)}-${Date.now() % 1000}`;
  delete state.projectUrl;
  saveState();
  await page.getByLabel("Email").fill(state.email);
  await page.getByLabel(/^Password/).fill(state.password);
  await page.getByRole("button", { name: "Create account" }).click();
  await page.getByRole("button", { name: /Open the example project/ }).waitFor({ timeout: 30_000 });
}
async function signedIn() {
  await page.goto(BASE);
  const create = page.getByRole("button", { name: /Create an account/ });
  if (await create.isVisible({ timeout: 4000 }).catch(() => false)) {
    // Not signed in (a fresh browser): sign in with the account the "web" scene created.
    if (!state.email) throw new Error("record the web scene first (it creates the account)");
    await page.getByRole("button", { name: "Sign in" }).first().click().catch(() => undefined);
    await page.getByLabel("Email").fill(state.email);
    await page.getByLabel(/^Password/).fill(state.password);
    await page.getByRole("button", { name: "Sign in" }).last().click();
    await sleep(1500);
  }
}

// ---------------------------------------------------------------- recording
const MAX_STILL = 1.4; // a screen that does not change is shown for at most this long
let lapses = []; // [wallStart, wallEnd, factor]: waits shown as a time-lapse
/** Run `fn` (a wait for a job or download) and show that stretch `factor` times faster. */
async function timelapse(factor, fn) {
  const a = Date.now() / 1000;
  try { await fn(); } finally { lapses.push([a, Date.now() / 1000, factor]); }
}
async function record(id, act) {
  const dir = path.join(WORK, id);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  const cdp = await ctx.newCDPSession(page);
  const frames = [];
  let offset = null; // screencast timestamp minus wall-clock time
  cdp.on("Page.screencastFrame", ({ data, metadata, sessionId }) => {
    const f = path.join(dir, `${String(frames.length).padStart(5, "0")}.jpg`);
    writeFileSync(f, Buffer.from(data, "base64"));
    offset ??= metadata.timestamp - Date.now() / 1000;
    frames.push({ f, t: metadata.timestamp });
    cdp.send("Page.screencastFrameAck", { sessionId }).catch(() => undefined);
  });
  lapses = [];
  await cdp.send("Page.startScreencast", { format: "jpeg", quality: 92, maxWidth: 1920, maxHeight: 1080, everyNthFrame: 1 });
  // A tiny repaint guarantees a first frame even on a still page.
  await page.mouse.move(mouse.x + 1, mouse.y); await page.mouse.move(mouse.x, mouse.y);
  await act();
  const end = Date.now() / 1000;
  await cdp.send("Page.stopScreencast");
  await cdp.detach();
  if (!frames.length) throw new Error(`${id}: no frames`);
  // Frame durations on screen: waits in a time-lapse run faster, and still stretches are capped.
  const lapseAt = (t) => lapses.find(([a, b]) => t >= a + offset && t < b + offset)?.[2] ?? 1;
  const shown = frames.map((fr, i) => {
    const next = i + 1 < frames.length ? frames[i + 1].t : end + offset;
    return Math.min(MAX_STILL, Math.max(0.001, next - fr.t) / lapseAt(fr.t));
  });
  const recorded = shown.reduce((s, d) => s + d, 0);
  // Hold the last frame until the scene's narration and tail have passed. Remotion's ffmpeg has no
  // fps or tpad filter, so the hold is the last frame's duration and -r 30 makes the rate constant.
  const need = (TIMING[id] ?? 8) + TAIL + 1.5;
  shown[shown.length - 1] += Math.max(0, need - recorded) + 0.5;
  const lines = [];
  frames.forEach((fr, i) => {
    lines.push(`file '${fr.f.replace(/\\/g, "/")}'`, `duration ${shown[i].toFixed(4)}`);
  });
  lines.push(`file '${frames.at(-1).f.replace(/\\/g, "/")}'`);
  writeFileSync(path.join(dir, "list.txt"), lines.join("\n"));
  execFileSync(FFMPEG, ["-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", path.join(dir, "list.txt"),
    "-r", "30", "-fps_mode", "cfr", "-pix_fmt", "yuv420p",
    "-c:v", "libx264", "-preset", "slow", "-crf", "16", "-movflags", "+faststart", path.join(OUT, `${id}.mp4`)]);
  const clipsFile = path.join(VIDEO, "src", "clips.json");
  let clips = {};
  try { clips = JSON.parse(readFileSync(clipsFile, "utf8")); } catch { /* first clip */ }
  clips[id] = Math.round(recorded * 100) / 100;
  writeFileSync(clipsFile, JSON.stringify(clips, null, 1) + "\n");
  console.log(`${id}: ${frames.length} frames, ${recorded.toFixed(1)} s recorded, narration ${TIMING[id]} s -> clips/${id}.mp4`);
}

// ---------------------------------------------------------------- scenes
const SCENES = {
  // The web app's start: create an account, land on the projects page.
  async web() {
    await page.goto(BASE);
    await page.getByRole("button", { name: /Create an account/ }).waitFor({ timeout: 30_000 });
    state.email = `maya${Date.now() % 100000}@example.test`;
    state.password = `Tour-${Math.random().toString(36).slice(2, 10)}-${Date.now() % 1000}`;
    delete state.projectUrl;
    saveState();
    await record("web", async () => {
      await sleep(700);
      await click(page.getByRole("button", { name: /Create an account/ }));
      await type(page.getByLabel("Email"), state.email);
      await type(page.getByLabel(/^Password/), state.password, 25);
      await click(page.getByRole("button", { name: "Create account" }), { pause: 2500 });
      await moveTo(900, 520, 900);
      await sleep(2000);
    });
  },

  async workspace() {
    await newAccount();
    await record("workspace", async () => {
      await sleep(600);
      await click(page.getByRole("button", { name: /Open the example project/ }), { pause: 300 });
      await page.waitForURL(/\/p\/project_/);
      state.projectUrl = page.url(); saveState();
      await idle();
      await dismissTips();
      await fly([4.3585, 52.0117], 16.3, 3200);
      await click(page.locator("label.basemap", { hasText: "Satellite" }).first(), { pause: 2200 });
      await click(page.locator("label.basemap", { hasText: "Terrain" }).first(), { pause: 2000 });
      await click(page.locator("label.basemap", { hasText: "Street" }).first(), { pause: 1500 });
      const slider = page.locator('[aria-label="Layers"] input[type=range]').nth(1);
      const b = await slider.boundingBox();
      if (b) await drag({ x: b.x + b.width * 0.85, y: b.y + b.height / 2 }, { x: b.x + b.width * 0.3, y: b.y + b.height / 2 }, 1100);
      await sleep(900);
      if (b) await drag({ x: b.x + b.width * 0.3, y: b.y + b.height / 2 }, { x: b.x + b.width * 0.85, y: b.y + b.height / 2 }, 900);
      await fly([4.3570, 52.0110], 15.2, 2600, { bearing: -12 });
    });
  },

  async explore() {
    await signedIn(); await openExample();
    await view([4.3585, 52.0116], 17.2);
    await record("explore", async () => {
      const box = await mapBox();
      const hit = await map().evaluate((el) => {
        const m = el.__map, c = m.getCanvas();
        const layers = m.getStyle().layers.filter((l) => l.id.startsWith("u-") && l.id.endsWith("-fill")).map((l) => l.id);
        for (let gy = 0.4; gy <= 0.7; gy += 0.04) for (let gx = 0.35; gx <= 0.65; gx += 0.03) {
          const p = [c.clientWidth * gx, c.clientHeight * gy];
          if (m.queryRenderedFeatures(p, { layers }).length) return p;
        }
        return [c.clientWidth / 2, c.clientHeight / 2];
      });
      await moveTo(box.x + hit[0], box.y + hit[1], 900);
      await page.mouse.down(); await sleep(60); await page.mouse.up();
      await sleep(2400);
      await page.keyboard.press("Escape");
      await click(page.getByTestId("tool-select-box"), { pause: 300 });
      await drag({ x: box.x + box.width * 0.36, y: box.y + box.height * 0.34 }, { x: box.x + box.width * 0.62, y: box.y + box.height * 0.62 }, 1300);
      await sleep(2000);
      await click(page.getByTestId("tool-measure-distance"), { pause: 300 });
      const pts = [[0.3, 0.55], [0.5, 0.42], [0.72, 0.5]];
      for (const [fx, fy] of pts) { await moveTo(box.x + box.width * fx, box.y + box.height * fy, 700); await page.mouse.down(); await sleep(50); await page.mouse.up(); await sleep(250); }
      await page.keyboard.press("Enter");
      await sleep(2200);
    });
  },

  async data() {
    await signedIn(); await openExample();
    await view([4.3585, 52.0116], 14);
    await record("data", async () => {
      await click(page.getByRole("button", { name: "Add Data" }), { pause: 900 });
      await moveTo(1500, 360, 800);
      await page.getByTestId("file-input").setInputFiles(path.join(ROOT, "fixtures", "small", "vector", "ne_110m_admin_0_countries.zip"));
      await sleep(1800);
      await click(page.getByTestId("import-run"), { pause: 400 });
      await timelapse(3, () => page.getByTestId("import-result").first().waitFor({ timeout: 60_000 }));
      await sleep(1500);
      await fly([10, 25], 1.6, 3500);
      await sleep(800);
      await page.getByRole("button", { name: "Done" }).click({ timeout: 1500 }).catch(() => undefined);
      await sleep(1500);
    });
  },

  async edit() {
    await signedIn(); await openExample();
    await view([10, 25], 1.6);
    await ensureLayers();
    for (const li of await page.locator('li[aria-label*="countries" i]').all()) await li.locator('input[type="checkbox"]').first().check().catch(() => undefined);
    await idle();
    await record("edit", async () => {
      const item = page.locator('li[aria-label*="countries" i]').first();
      const label = await item.getAttribute("aria-label");
      await click(item.getByRole("button", { name: label, exact: true }).first(), { pause: 900 });
      await click(item.getByTestId("open-table"), { pause: 1500 });
      const table = page.getByTestId("attribute-table");
      await click(table.getByRole("button", { name: "Query builder" }), { pause: 800 });
      const qb = table.getByTestId("query-builder");
      const field = qb.getByLabel("Condition 1 field");
      await click(field, { pause: 200 });
      const options = await field.locator("option").allTextContents();
      const pop = options.find((o) => /^POP_EST$/i.test(o)) ?? options.find((o) => /pop/i.test(o)) ?? options[1];
      await field.selectOption({ label: pop });
      await sleep(500);
      await qb.getByLabel("Condition 1 operator").selectOption(">");
      await type(qb.getByLabel("Condition 1 value"), "100000000", 70);
      await sleep(500);
      await click(qb.getByTestId("qb-run"), { pause: 3200 });
      await click(table.getByRole("button", { name: "Clear filter" }), { pause: 1200 });
    });
  },

  async analysis() {
    await signedIn(); await openExample();
    await view([4.3585, 52.0116], 16.4);
    await record("analysis", async () => {
      await click(page.getByRole("button", { name: "Analyze", exact: true }), { pause: 1200 });
      await moveTo(1700, 300, 700);
      await sleep(600);
      await click(page.getByTestId("tool-buffer"), { pause: 900 });
      const form = page.getByTestId("analysis-form");
      const layer = form.getByLabel("Layer", { exact: true });
      const opts = await layer.locator("option").allTextContents();
      const shops = opts.find((o) => /shops/i.test(o)) ?? opts[1];
      await click(layer, { pause: 200 });
      await layer.selectOption({ label: shops });
      await sleep(400);
      await type(form.getByLabel("Distance", { exact: true }), "30", 120);
      await click(form.getByLabel("Merge overlapping buffers"), { pause: 300 });
      await sleep(300);
      await click(page.getByTestId("analysis-run"), { pause: 500 });
      await timelapse(4, async () => {
        await page.getByTestId("job-item").first().waitFor({ timeout: 30_000 });
        await page.waitForFunction(() => document.querySelector('[data-testid="job-item"]')?.getAttribute("data-state") === "succeeded", null, { timeout: 120_000 }).catch(() => undefined);
      });
      await sleep(2500);
      await fly([4.3585, 52.0116], 16.9, 2500);
    });
  },

  async imagery() {
    await signedIn(); await openExample();
    await view([4.3571, 52.0116], 13.8);
    await record("imagery", async () => {
      await click(page.getByTestId("open-compare"), { pause: 900 });
      await click(page.getByLabel("Split view"), { pause: 1500 });
      const right = page.getByLabel(/Right pane basemap|basemap/i).last();
      if (await right.isVisible().catch(() => false)) { await click(right, { pause: 200 }); await right.selectOption({ label: "Satellite" }).catch(() => undefined); }
      await sleep(2500);
      await fly([4.3585, 52.0105], 15, 3000);
      await sleep(1200);
      await click(page.getByLabel("Split view"), { pause: 800 });
      await page.getByTestId("open-compare").click().catch(() => undefined);
      await click(nav("Imagery"), { pause: 1200 });
      const search = page.getByTestId("stac-search");
      if (await search.isVisible().catch(() => false)) {
        await click(search, { pause: 300 });
        await timelapse(4, () => page.getByTestId("stac-item").first().waitFor({ timeout: 30_000 }).catch(() => undefined));
        await moveTo(1720, 640, 900);
        await sleep(1800);
      }
    });
  },

  async terrain() {
    await signedIn(); await openExample();
    await view([4.3577, 52.0117], 16.2);
    await record("terrain", async () => {
      await click(nav("Terrain"), { pause: 900 });
      await click(page.getByTestId("view3d-toggle"), { pause: 1500 });
      await map().evaluate((el) => el.__map.easeTo({ pitch: 62, bearing: -30, zoom: 16.6, duration: 4000 }));
      await sleep(4300);
      await map().evaluate((el) => el.__map.easeTo({ bearing: 25, duration: 6000 }));
      await sleep(6300);
    });
    await page.getByTestId("view3d-toggle").click().catch(() => undefined);
  },

  async routes() {
    await signedIn(); await openExample();
    await view([4.362, 52.008], 13.4);
    await record("routes", async () => {
      const box = page.getByLabel(/^Search places, addresses, coordinates/);
      await type(box, "Stadhuis Delft", 70);
      const dirTo = page.getByRole("option", { name: "Directions to Stadhuis Delft" });
      await dirTo.waitFor({ timeout: 20_000 });
      await sleep(600);
      await moveTo(...Object.values(await center(dirTo)), 600);
      await dirTo.dispatchEvent("mousedown");
      await sleep(900);
      const panel = page.getByTestId("directions-panel");
      await type(panel.getByTestId("stop-0").getByRole("textbox"), "52.0067, 4.3563", 60);
      const sug = panel.getByTestId("stop-0").getByRole("option").first();
      await sug.waitFor({ timeout: 15_000 });
      await sug.dispatchEvent("mousedown");
      await click(panel.getByRole("button", { name: "Route", exact: true }), { pause: 300 });
      await timelapse(4, () => panel.getByTestId("route-result").waitFor({ timeout: 60_000 }));
      await sleep(1500);
      await type(panel.getByLabel("Minutes"), "5, 10", 90);
      await click(panel.getByRole("button", { name: "Find reachable area" }), { pause: 300 });
      await timelapse(8, () => panel.getByTestId("reach-population-row").nth(1).waitFor({ timeout: 180_000 }));
      // Let the streets show through the reachable area.
      await page.locator('[aria-label="Layers"] input[type=range]').first().fill("35").catch(() => undefined);
      await panel.getByTestId("reach-population-row").first().scrollIntoViewIfNeeded();
      await fly([4.362, 52.008], 12.6, 2500);
      await sleep(1500);
    });
  },

  async print() {
    await signedIn(); await openExample();
    await view([4.3585, 52.0116], 15.6);
    await ensureLayers();
    await record("print", async () => {
      await click(page.getByRole("button", { name: "Buildings", exact: true }).first(), { pause: 1000 });
      const type = page.getByTestId("renderer-type");
      await click(type, { pause: 200 });
      await type.selectOption("categorized");
      await timelapse(3, () => page.getByTestId("symbology-message").waitFor({ timeout: 60_000 }).catch(() => undefined));
      await sleep(2500);
      await click(page.getByTestId("open-print"), { pause: 1200 });
      const add = page.getByTestId("new-layout");
      if (await add.isVisible().catch(() => false)) await click(add, { pause: 1000 });
      await page.getByTestId("print-preview").waitFor({ timeout: 30_000 }).catch(() => undefined);
      await sleep(4000);
    });
  },

  async offline() {
    await signedIn(); await openExample();
    await view([4.3585, 52.0116], 14.2);
    await record("offline", async () => {
      await click(nav("Offline"), { pause: 1500 });
      await moveTo(1720, 420, 900);
      await sleep(1500);
      await page.getByTestId("offline-panel").evaluate((el) => el.scrollBy({ top: 420, behavior: "smooth" })).catch(() => undefined);
      await sleep(2500);
      await page.getByTestId("offline-panel").evaluate((el) => el.scrollBy({ top: 420, behavior: "smooth" })).catch(() => undefined);
      await sleep(2500);
    });
  },

  async anywhere() {
    await signedIn();
    await page.goto(BASE);
    await page.getByTestId("new-blank").waitFor({ timeout: 30_000 });
    await record("anywhere", async () => {
      await sleep(500);
      await click(page.getByTestId("new-blank"), { pause: 600 });
      await type(page.getByTestId("start-where-search"), "Jaipur", 90);
      await page.locator(".start-where-place").first().waitFor({ timeout: 20_000 });
      await sleep(500);
      await click(page.locator(".start-where-place").first(), { pause: 400 });
      await page.getByRole("button", { name: /^Create( project)?$/ }).click({ timeout: 3000 }).catch(() => undefined);
      await page.waitForURL(/\/p\/project_/);
      await idle();
      await dismissTips();
      await fly([75.8235, 26.9239], 15.2, 3000);
      await click(nav("Browse Data"), { pause: 1200 });
      await click(page.locator('[data-testid=area-item][data-dataset="osm.buildings"] [data-testid=area-get]'), { pause: 400 });
      await sleep(800);
      await click(page.locator('[data-testid=area-item][data-dataset="osm.roads"] [data-testid=area-get]'), { pause: 400 });
      await timelapse(8, () => page.waitForFunction(() => !document.querySelector('[data-testid=area-item][data-dataset="osm.roads"]')?.textContent?.includes("Downloading"), null, { timeout: 90_000 }).catch(() => undefined));
      await sleep(3000);
    });
  },
};

const order = ["web", "workspace", "explore", "data", "edit", "analysis", "imagery", "terrain", "routes", "print", "offline", "anywhere"];
for (const id of order) {
  if (only.length && !only.includes(id)) continue;
  try {
    await SCENES[id]();
  } catch (e) {
    console.log(`${id}: FAILED ${e.message.split("\n")[0]}`);
    await page.screenshot({ path: path.join(WORK, `${id}-failed.png`) }).catch(() => undefined);
  }
}
await browser.close();
