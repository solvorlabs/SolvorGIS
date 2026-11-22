/**
 * Hosted web: MAP-01..03 and OUT-04 flows plus the Phase 1 exit gate (open a public layer,
 * inspect and select it, reorder and change opacity, save and reopen, open a shared map in a
 * narrow browser, unpublish propagation, account isolation).
 */
import { type Browser, type Page, expect, test } from "@playwright/test";
import { SINGLE_FILL_OPACITY, featurePoint, geodesicDistance, jumpTo, mapBox, mapState, randomCredentials, selectionTotal, styleLayer, unproject, unselectedFillOpacity, waitMapIdle } from "./helpers";

test.describe.configure({ mode: "serial" });

const owner = randomCredentials();
let projectUrl = "";
let publicUrl = "";

async function signUp(page: Page, creds = owner) {
  await page.goto("/");
  await page.getByRole("button", { name: /Create an account/ }).click();
  await page.getByLabel("Email").fill(creds.email);
  await page.getByLabel(/^Password/).fill(creds.password);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page.getByRole("button", { name: /Open the example project/ })).toBeVisible();
}

async function signIn(page: Page, creds = owner) {
  await page.goto("/");
  await page.getByLabel("Email").fill(creds.email);
  await page.getByLabel(/^Password/).fill(creds.password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible();
}

async function saved(page: Page) {
  await expect(page.getByTestId("save-state")).toHaveText(/^Saved/, { timeout: 15_000 });
}

test("first use: example project, map renders public layers", async ({ page }) => {
  await signUp(page);
  await page.getByRole("button", { name: /Open the example project/ }).click();
  await expect(page).toHaveURL(/\/p\/project_/);
  projectUrl = page.url();
  await waitMapIdle(page);
  const st = await mapState(page);
  expect(st.layers).toContain("bm-background");
  expect(st.layers.some((l) => l.endsWith("-fill"))).toBe(true);
  await expect(page.getByLabel("Try this")).toBeVisible();
});

test("MAP-01: add and remove public layers, groups, visibility, opacity, order, basemaps", async ({ page }) => {
  await signIn(page);
  await page.goto(projectUrl);
  await waitMapIdle(page);
  // Browse Data -> Add to map
  await page.getByRole("button", { name: "Browse Data" }).click();
  const roads = page.locator(".catalog-item", { hasText: "Roads and paths" });
  await expect(roads).toContainText("ODbL-1.0");
  await roads.getByRole("button", { name: "Add to map" }).click();
  await expect(page.getByRole("checkbox", { name: "Show Roads and paths" })).toBeChecked();
  await waitMapIdle(page);
  const roadLayerId = `u-${await page.locator('li[aria-label="Roads and paths"]').getAttribute("data-layer-id")}-line`;
  expect((await mapState(page)).layers).toContain(roadLayerId);

  // Group visibility hides children without changing their own toggle.
  await page.getByRole("checkbox", { name: "Show Base data" }).uncheck();
  await waitMapIdle(page);
  const bFill = `u-${await page.locator('li[aria-label="Buildings"]').getAttribute("data-layer-id")}-fill`;
  expect((await styleLayer(page, bFill))?.layout?.visibility).toBe("none");
  await expect(page.getByRole("checkbox", { name: "Show Buildings" })).toBeChecked();
  await page.getByRole("checkbox", { name: "Show Base data" }).check();
  await waitMapIdle(page);
  expect((await styleLayer(page, bFill))?.layout?.visibility).toBe("visible");

  // Opacity on overlapping layers
  await page.getByRole("slider", { name: "Buildings opacity" }).fill("40");
  await waitMapIdle(page);
  const fill = await styleLayer(page, bFill);
  expect(unselectedFillOpacity(fill)).toBeCloseTo(SINGLE_FILL_OPACITY * 0.4, 6);

  // Reorder with keyboard-accessible buttons: Base data above Points of interest
  const before = (await mapState(page)).layers;
  await page.getByRole("button", { name: "Move Base data up" }).click();
  await waitMapIdle(page);
  const after = (await mapState(page)).layers;
  const poiId = `u-${await page.locator('li[aria-label="Shops and amenities"]').getAttribute("data-layer-id")}-circle`;
  const poi = (ls: string[]) => ls.indexOf(poiId);
  const bld = (ls: string[]) => ls.indexOf(bFill);
  expect(poi(before)).toBeGreaterThan(bld(before));
  expect(bld(after)).toBeGreaterThan(poi(after));

  // Nested group: move roads into a new group
  await page.getByLabel("New group name").fill("Transport");
  await page.getByRole("button", { name: "Add group" }).click();
  await page.getByRole("button", { name: "Roads and paths", exact: true }).click();
  await page.getByRole("combobox", { name: /^Group/ }).selectOption({ label: "Transport" });
  await expect(page.getByRole("list", { name: "Transport layers" })).toContainText("Roads and paths");

  // Remove: add a second public layer, then remove it from the tree and the map style.
  if (!(await page.locator(".catalog-item").first().isVisible())) await page.getByRole("button", { name: "Browse Data" }).click();
  await page.locator(".catalog-item", { hasText: "Railways and trams" }).getByRole("button", { name: "Add to map" }).click();
  await waitMapIdle(page);
  const railId = `u-${await page.locator('li[aria-label="Railways and trams"]').getAttribute("data-layer-id")}-line`;
  expect((await mapState(page)).layers).toContain(railId);
  await page.getByRole("button", { name: "Railways and trams", exact: true }).click();
  await page.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(page.locator('li[aria-label="Railways and trams"]')).toHaveCount(0);
  await waitMapIdle(page);
  expect((await mapState(page)).layers).not.toContain(railId);

  // Basemap switch keeps the camera
  const cam = await mapState(page);
  await page.getByRole("radio", { name: "Satellite" }).check();
  await waitMapIdle(page);
  const cam2 = await mapState(page);
  expect(cam2.layers).toContain("bm-imagery");
  expect(cam2.center[0]).toBeCloseTo(cam.center[0], 9);
  expect(cam2.zoom).toBeCloseTo(cam.zoom, 9);
  await page.getByRole("radio", { name: "Terrain" }).check();
  await waitMapIdle(page);
  expect((await mapState(page)).layers).toContain("bm-hillshade");
  await page.getByRole("radio", { name: "Street" }).check();
  await saved(page);
});

test("MAP-03: identify, popup, highlight and exact selection (box, polygon, freehand, proximity)", async ({ page }) => {
  await signIn(page);
  await page.goto(projectUrl);
  await jumpTo(page, [4.3585, 52.0116], 17);
  // Identify a building: popup + matching highlight + details table with the same id
  const p = await featurePoint(page, "-fill", "buildings");
  await page.mouse.click(p.x, p.y);
  const popup = page.getByTestId("feature-popup");
  await expect(popup).toContainText(`ID ${p.id}`);
  await popup.getByRole("button", { name: "Details" }).click();
  await expect(page.getByTestId("selection-summary")).toContainText("1 feature selected by click");
  await expect(page.getByRole("button", { name: `Zoom to feature ${p.id}` })).toBeVisible();
  await expect(page.getByLabel("Try this")).toHaveCount(0);

  // Box selection (render preselection, then exact query) compared with the API oracle
  const box = await mapBox(page);
  const a = { x: box.x + box.width * 0.35, y: box.y + box.height * 0.35 };
  const b = { x: box.x + box.width * 0.6, y: box.y + box.height * 0.6 };
  // Geographic corners *before* the drag: the selection opens the Inspect panel, which resizes the map.
  const [x0, y0] = await unproject(page, a.x, a.y);
  const [x1, y1] = await unproject(page, b.x, b.y);
  await page.getByTestId("tool-select-box").click();
  await page.mouse.move(a.x, a.y);
  await page.mouse.down();
  await page.mouse.move(b.x, b.y, { steps: 8 });
  await page.mouse.up();
  await expect(page.getByTestId("selection-summary")).toContainText("selected by box (intersects)");
  const boxCount = selectionTotal((await page.getByTestId("selection-summary").textContent()) ?? "");
  const poly = { type: "Polygon", coordinates: [[[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]] };
  let oracle = 0;
  for (const ds of ["osm.buildings", "osm.water", "osm.pois", "osm.roads"]) {
    const r = await page.request.post("/api/v1/query", { headers: { "X-Solvor-Request": "1" }, data: { datasetLogicalId: ds, geometry: poly, predicate: "intersects" } });
    oracle += ((await r.json()) as { ids: number[] }).ids.length;
  }
  expect(boxCount).toBe(oracle);

  // Containment: same box, "completely inside" never returns more
  await page.getByLabel("Selection rule").selectOption("within");
  await page.mouse.move(a.x, a.y);
  await page.mouse.down();
  await page.mouse.move(b.x, b.y, { steps: 8 });
  await page.mouse.up();
  await expect(page.getByTestId("selection-summary")).toContainText("(within)");
  const withinCount = selectionTotal((await page.getByTestId("selection-summary").textContent()) ?? "");
  expect(withinCount).toBeLessThanOrEqual(boxCount);
  expect(withinCount).toBeGreaterThan(0);
  await page.getByLabel("Selection rule").selectOption("intersects");

  // Polygon (keyboard finish) and freehand lasso
  await page.getByTestId("tool-select-polygon").click();
  await page.mouse.click(box.x + box.width * 0.4, box.y + box.height * 0.4);
  await page.mouse.click(box.x + box.width * 0.55, box.y + box.height * 0.42);
  await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.58);
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("selection-summary")).toContainText("selected by polygon");
  await page.getByTestId("tool-select-freehand").click();
  await page.mouse.move(box.x + box.width * 0.42, box.y + box.height * 0.42);
  await page.mouse.down();
  for (const [fx, fy] of [[0.55, 0.43], [0.57, 0.55], [0.45, 0.58], [0.4, 0.5]]) await page.mouse.move(box.x + box.width * (fx as number), box.y + box.height * (fy as number), { steps: 6 });
  await page.mouse.up();
  await expect(page.getByTestId("selection-summary")).toContainText("selected by freehand");

  // Proximity: 25 m around a clicked point
  await page.getByLabel("Distance (m)").fill("25");
  await page.getByTestId("tool-select-proximity").click();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await expect(page.getByTestId("selection-summary")).toContainText("selected by proximity (dwithin)");

  // Escape exits the mode before closing the panel
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("mode-chip")).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Inspect" }).or(page.locator("section[aria-label=Inspect]"))).toBeVisible();

  // Accessible list of features in view
  await page.getByTestId("list-in-view").click();
  await expect(page.getByRole("list", { name: "Features in view" }).getByRole("listitem").first()).toBeVisible();
});

test("MAP-02: measurement, coordinates, scale/north, bookmarks survive reload", async ({ page }) => {
  await signIn(page);
  await page.goto(projectUrl);
  await jumpTo(page, [4.3571, 52.0116], 15);
  const box = await mapBox(page);
  // Distance
  await page.getByTestId("tool-measure-distance").click();
  const p1 = { x: box.x + box.width * 0.3, y: box.y + box.height * 0.5 };
  const p2 = { x: box.x + box.width * 0.7, y: box.y + box.height * 0.45 };
  await page.mouse.click(p1.x, p1.y);
  await page.mouse.click(p2.x, p2.y);
  await page.keyboard.press("Enter");
  const expected = geodesicDistance(await unproject(page, p1.x, p1.y), await unproject(page, p2.x, p2.y));
  const text = (await page.getByTestId("measure-readout").textContent()) ?? "";
  const m = text.match(/Distance ([\d.]+) (m|km)/);
  expect(m).not.toBeNull();
  const got = Number(m?.[1]) * (m?.[2] === "km" ? 1000 : 1);
  expect(Math.abs(got - expected) / expected).toBeLessThan(0.002);
  // Area and bearing
  await page.getByTestId("tool-measure-area").click();
  for (const [fx, fy] of [[0.4, 0.4], [0.6, 0.4], [0.6, 0.6], [0.4, 0.6]]) await page.mouse.click(box.x + box.width * (fx as number), box.y + box.height * (fy as number));
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("measure-readout")).toContainText(/Area [\d.]+ (ha|m²|km²) · perimeter/);
  await page.getByTestId("tool-measure-bearing").click();
  await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.7);
  await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.3);
  await expect(page.getByTestId("measure-readout")).toContainText(/Bearing (0\.\d|359\.\d)°/);
  // Elevation sample (engine on the hosted adapter)
  await page.getByTestId("tool-elevation").click();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await expect(page.getByTestId("measure-readout")).toContainText(/Elevation -?\d+\.\d\d m/);
  await page.keyboard.press("Escape");

  // Coordinate cursor and DMS toggle
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await expect(page.getByTestId("cursor-coords")).toHaveText(/^52\.\d{5}, 4\.\d{5}$/);
  await page.getByTestId("cursor-coords").click();
  await expect(page.getByTestId("cursor-coords")).toHaveText(/52°\d\d′[\d.]+″N 4°/);
  await expect(page.locator(".maplibregl-ctrl-scale")).toBeVisible();
  await expect(page.locator(".maplibregl-ctrl-compass")).toBeVisible();

  // Navigate by coordinates and by bounding box from the search field. Place and coordinate
  // results from the host arrive after a short delay and go first, so pick the result itself.
  const search = page.getByLabel(/^Search places, addresses, coordinates/);
  await search.fill("52.0080, 4.3700");
  await page.getByRole("option", { name: /^Go to 52\.008/ }).first().dispatchEvent("mousedown");
  await page.waitForTimeout(900);
  await waitMapIdle(page);
  const c = (await mapState(page)).center;
  expect(c[0]).toBeCloseTo(4.37, 4);
  expect(c[1]).toBeCloseTo(52.008, 4);
  await search.fill("bbox 4.35,52.00,4.37,52.02");
  await page.getByRole("option", { name: /^Zoom to box/ }).dispatchEvent("mousedown");
  await page.waitForTimeout(900);
  await waitMapIdle(page);
  const c2 = (await mapState(page)).center;
  expect(c2[0]).toBeCloseTo(4.36, 2);
  expect(c2[1]).toBeCloseTo(52.01, 2);

  // Bookmark, then reload and restore
  await page.getByRole("button", { name: "Bookmarks", exact: true }).click();
  await page.getByLabel("Bookmark name").fill("Markt");
  await page.getByRole("button", { name: "Save current view" }).click();
  await saved(page);
  const bmCenter = (await mapState(page)).center;
  await page.reload();
  await waitMapIdle(page);
  await jumpTo(page, [4.30, 51.97], 13);
  await saved(page);
  await page.getByRole("button", { name: "Bookmarks", exact: true }).click();
  await page.getByRole("button", { name: "Markt", exact: true }).click();
  await page.waitForTimeout(900);
  await waitMapIdle(page);
  const back = (await mapState(page)).center;
  expect(back[0]).toBeCloseTo(bmCenter[0], 4);
  expect(back[1]).toBeCloseTo(bmCenter[1], 4);
});

test("save and reopen: durable intent persists, transient selection does not", async ({ page }) => {
  await signIn(page);
  await page.goto(projectUrl);
  await waitMapIdle(page);
  await expect(page.getByRole("slider", { name: "Buildings opacity" })).toHaveValue("40");
  await expect(page.getByRole("list", { name: "Transport layers" })).toContainText("Roads and paths");
  const tree = page.getByRole("list", { name: "Layer tree, top layer first" });
  await expect(tree.locator(":scope > li").first()).toHaveAttribute("aria-label", "Transport");
  await expect(tree.locator(":scope > li").nth(1)).toHaveAttribute("aria-label", "Base data");
  await expect(page.getByTestId("feature-popup")).toHaveCount(0);
  // Rename (autosaved) and reopen from the project list
  await page.getByLabel("Project name").fill("Delft exit gate");
  await saved(page);
  await page.getByRole("button", { name: "All projects" }).click();
  await page.getByRole("button", { name: "Delft exit gate", exact: true }).click();
  await waitMapIdle(page);
  await expect(page.getByLabel("Project name")).toHaveValue("Delft exit gate");
});

async function anonymousNarrow(browser: Browser) {
  const ctx = await browser.newContext({ viewport: { width: 375, height: 812 }, isMobile: false, hasTouch: true });
  return { ctx, page: await ctx.newPage() };
}

test("OUT-04: publish a revision, open it read-only in a narrow anonymous browser, then unpublish", async ({ page, browser, baseURL }) => {
  await signIn(page);
  await page.goto(projectUrl);
  await waitMapIdle(page);
  await saved(page);
  await page.getByRole("button", { name: "Share", exact: true }).click();
  const publish = page.getByTestId("publish");
  await expect(publish).toBeDisabled();
  await page.getByTestId("publish-consent").check();
  await publish.click();
  const link = page.getByTestId("public-link").first();
  await expect(link).toBeVisible();
  publicUrl = (await link.getAttribute("href")) as string;
  expect(publicUrl).toMatch(/\/m\/[0-9A-Za-z]{22}$/);

  const { ctx, page: viewer } = await anonymousNarrow(browser);
  await viewer.goto(new URL(publicUrl, baseURL).toString());
  await expect(viewer.getByRole("heading", { name: "Delft exit gate" })).toBeVisible();
  await waitMapIdle(viewer);
  // Map-first narrow layout: layers drawer closed, no horizontal page scroll, read-only.
  await expect(viewer.getByRole("region", { name: "Layers" })).toHaveCount(0);
  expect(await viewer.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await expect(viewer.getByLabel("Project name")).toHaveCount(0);
  await viewer.locator("header.topbar").getByRole("button", { name: "Layers" }).click();
  await expect(viewer.getByRole("checkbox", { name: "Show Buildings" })).toBeVisible();
  // Identify works from public tile attributes; private API stays closed.
  await viewer.locator("header.topbar").getByRole("button", { name: "Layers" }).click();
  await jumpTo(viewer, [4.3585, 52.0116], 18);
  const pt = await featurePoint(viewer, "-fill");
  await viewer.mouse.click(pt.x, pt.y);
  await expect(viewer.getByTestId("feature-popup")).toContainText(`ID ${pt.id}`);
  const priv = await viewer.request.get("/api/v1/projects");
  expect(priv.status()).toBe(401);
  const body = await (await viewer.request.get(`/api/v1/public/${publicUrl.split("/").pop()}`)).text();
  expect(body).not.toContain(owner.email);
  expect(body).not.toContain(projectUrl.split("/").pop() as string);

  // Unpublish propagates: the viewer link stops working.
  await page.getByTestId("unpublish").first().click();
  await expect(page.getByText("(unpublished)").first()).toBeVisible();
  const gone = await viewer.request.get(`/api/v1/public/${publicUrl.split("/").pop()}`, { headers: { "Cache-Control": "no-cache" } });
  expect(gone.status()).toBe(410);
  expect(gone.headers()["cache-control"]).toBe("no-store");
  await viewer.reload();
  await expect(viewer.getByRole("heading", { name: "Map no longer published" })).toBeVisible();
  await ctx.close();
});

test("hosted account isolation: another account cannot open the project", async ({ browser, baseURL }) => {
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  await signUp(page, randomCredentials());
  await page.goto(new URL(new URL(projectUrl).pathname, baseURL).toString());
  await expect(page.getByRole("heading", { name: "Recent projects" })).toBeVisible();
  await expect(page.getByTestId("recent-project")).toHaveCount(0);
  const r = await page.request.get(`/api/v1/projects/${projectUrl.split("/").pop()}`);
  expect(r.status()).toBe(404);
  await ctx.close();
});
