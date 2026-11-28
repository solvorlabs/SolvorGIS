"""Linux desktop gate sessions: the core offline workflow driven over WebDriver.

    python3 tests/gates/core/linux_sessions.py --app <binary or AppImage> --mode offline \
        --workspace <dir> --out <evidence dir> --expected <json>

Started by tests/gates/core/linux_desktop.py, inside a network namespace for the offline mode.
Standard library only (see linux_webdriver.py). It mirrors tests/e2e/desktop.spec.ts (sessions 1
and 2) and adds what the Windows install test covers in other specs: search, directions and a
drive-time area (routing worker), 3D terrain with buildings, and PDF/PNG exports.

Session 1 opens the example project with networking blocked, checks layers, identify,
         box selection (against the engine's exact query), search, directions, a drive-time area
         with its population, measurement, a DEM sample (against the gate's independent value),
         3D terrain and buildings, exports, edits the project and closes; session 2 relaunches and
         checks the saved project. A request to the internet must fail, and every request the page
         made must be local.
Automated sessions (navigator.webdriver) always draw stored maps and never use online services
(decision 0023), so the online check is not done here: linux_desktop.py launches the app normally
and drives it with xdotool.
Writes <out>/sessions-<label>-<mode>.json and screenshots <out>/<label>-<mode>-*.png.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import shutil
import subprocess
import sys
import time
import traceback
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from linux_webdriver import Driver, Session, WebDriverError, app_pids  # noqa: E402

PROJECT = "Linux desktop gate"
CANARY = "https://example.com/"
LOCAL = ("tauri://", "solvor://", "ipc://", "http://tauri.localhost", "http://ipc.localhost", "http://solvor.localhost",
         "blob:", "data:", "about:")

# Page helpers, defined once per page load (window.__sgis).
HELPERS = r"""
if (!window.__sgis) {
  const MAP = '[data-testid="map"]';
  const map = () => document.querySelector(MAP).__map;
  const name = (el) => (el.getAttribute('aria-label') || el.innerText || el.value || '').trim();
  const visible = (el) => !!(el && el.offsetParent !== null && el.getClientRects().length);
  const labelled = (text) => {
    const direct = [...document.querySelectorAll(`[aria-label="${text}"]`)].filter(visible);
    if (direct.length) return direct[0];
    for (const l of document.querySelectorAll('label')) {
      if (!visible(l) || !l.innerText.trim().startsWith(text)) continue;
      if (l.htmlFor) return document.getElementById(l.htmlFor);
      const c = l.querySelector('input,select,textarea');
      if (c) return c;
    }
    return null;
  };
  const button = (text, exact, root) => [...(root || document).querySelectorAll('button,[role="button"],[role="option"]')]
    .filter(visible).find((b) => exact ? name(b) === text : name(b).includes(text)) || null;
  const setValue = (el, v) => {
    const proto = el.tagName === 'SELECT' ? HTMLSelectElement.prototype : el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };
  const idle = () => !!document.querySelector(MAP + '[data-idle="1"]');
  const box = () => { const r = document.querySelector(MAP).getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; };
  const featurePoint = (suffix, srcLayer) => {
    const m = map();
    const layers = m.getStyle().layers.filter((l) => l.id.startsWith('u-') && l.id.endsWith(suffix) && (!srcLayer || l['source-layer'] === srcLayer)).map((l) => l.id);
    const c = m.getCanvas(); const w = c.clientWidth; const h = c.clientHeight;
    const qs = m.getStyle().layers.filter((l) => l.id.startsWith('u-') && (l.id.endsWith('-fill') || l.id.endsWith('-line') || l.id.endsWith('-circle'))).map((l) => l.id);
    for (let gy = 0.35; gy <= 0.75; gy += 0.05) for (let gx = 0.3; gx <= 0.75; gx += 0.03) {
      const p = [w * gx, h * gy];
      const f = m.queryRenderedFeatures(p, { layers })[0];
      if (f && typeof f.id === 'number') {
        const all = m.queryRenderedFeatures([[p[0] - 6, p[1] - 6], [p[0] + 6, p[1] + 6]], { layers: qs });
        if (all.length > 0 && all.every((x) => x.id === f.id)) return { x: p[0], y: p[1], id: f.id };
      }
    }
    return null;
  };
  window.__sgis = { map, name, visible, labelled, button, setValue, idle, box, featurePoint };
}
"""


def vincenty_m(a: tuple[float, float], b: tuple[float, float]) -> float:
    """Geodesic distance on WGS 84 (Vincenty inverse), an independent check of the measure tool."""
    A, F = 6378137.0, 1 / 298.257223563
    B = A * (1 - F)
    L = math.radians(b[0] - a[0])
    u1, u2 = math.atan((1 - F) * math.tan(math.radians(a[1]))), math.atan((1 - F) * math.tan(math.radians(b[1])))
    su1, cu1, su2, cu2 = math.sin(u1), math.cos(u1), math.sin(u2), math.cos(u2)
    lam = L
    for _ in range(200):
        sl, cl = math.sin(lam), math.cos(lam)
        ss = math.hypot(cu2 * sl, cu1 * su2 - su1 * cu2 * cl)
        cs = su1 * su2 + cu1 * cu2 * cl
        sig = math.atan2(ss, cs)
        sa = cu1 * cu2 * sl / ss
        c2a = 1 - sa * sa
        c2sm = cs - 2 * su1 * su2 / c2a if c2a else 0.0
        C = F / 16 * c2a * (4 + F * (4 - 3 * c2a))
        prev = lam
        lam = L + (1 - C) * F * sa * (sig + C * ss * (c2sm + C * cs * (-1 + 2 * c2sm * c2sm)))
        if abs(lam - prev) < 1e-12:
            break
    u_sq = c2a * (A * A - B * B) / (B * B)
    k1 = u_sq / 1024 * (256 + u_sq * (-128 + u_sq * (74 - 47 * u_sq)))
    k2 = u_sq / 16384 * (4096 + u_sq * (-768 + u_sq * (320 - 175 * u_sq)))
    ds = k2 * ss * (c2sm + k2 / 4 * (cs * (-1 + 2 * c2sm * c2sm) - k2 / 6 * c2sm * (-3 + 4 * ss * ss) * (-3 + 4 * c2sm * c2sm)))
    return B * (1 + k1) * (sig - ds)


class Run:
    def __init__(self, s: Session, out: Path, mode: str) -> None:
        self.s, self.out, self.mode = s, out, mode
        self.steps: list[dict] = []
        self.facts: dict = {}
        self.shots: list[str] = []

    def h(self) -> None:
        self.s.js(HELPERS)

    def js(self, body: str, *args: object) -> object:
        self.h()
        return self.s.js("const S = window.__sgis;" + body, *args)

    def wait(self, body: str, *args: object, timeout: float = 60, what: str = "") -> object:
        self.h()
        return self.s.wait("const S = window.__sgis;" + body, *args, timeout=timeout, what=what)

    def step(self, name: str, fn) -> None:
        t0 = time.time()
        try:
            detail = fn()
            self.steps.append({"step": name, "ok": True, "seconds": round(time.time() - t0, 1), **({"detail": detail} if detail else {})})
            print(f"PASS {name} {detail if detail else ''}", flush=True)
        except Exception as e:  # noqa: BLE001 - record and carry on with the remaining steps
            self.steps.append({"step": name, "ok": False, "seconds": round(time.time() - t0, 1), "error": f"{type(e).__name__}: {e}"[:1500]})
            print(f"FAIL {name}: {e}", flush=True)
            traceback.print_exc()
            self.shot(f"fail-{name}")

    def shot(self, label: str) -> None:
        """The webview (WebDriver) and the whole X screen (ImageMagick `import`), as evidence."""
        try:
            p = self.s.screenshot(self.out / f"{self.mode}-{label}.png")
            self.shots.append(p.name)
        except Exception as e:  # noqa: BLE001
            print(f"screenshot {label} failed: {e}", flush=True)
        if os.environ.get("DISPLAY") and shutil.which("import"):
            x = self.out / f"{self.mode}-{label}-screen.png"
            if subprocess.run(["import", "-window", "root", str(x)], capture_output=True, timeout=60).returncode == 0:
                self.shots.append(x.name)

    def idle(self, timeout: float = 60) -> None:
        self.wait("return S.idle();", timeout=timeout, what="map idle")
        time.sleep(0.3)
        self.wait("return S.idle();", timeout=timeout, what="map idle")

    def jump(self, center: list[float], zoom: float, pitch: float = 0, bearing: float = 0) -> None:
        self.js("S.map().jumpTo({center: arguments[0], zoom: arguments[1], pitch: arguments[2], bearing: arguments[3]});",
                center, zoom, pitch, bearing)
        self.idle()

    def click_button(self, text: str, exact: bool = False, within: str | None = None) -> None:
        ok = self.wait("const root = arguments[2] ? document.querySelector(arguments[2]) : document;"
                       "const b = root && S.button(arguments[0], arguments[1], root); if (!b || b.disabled) return false; b.click(); return true;",
                       text, exact, within, timeout=30, what=f"button {text!r}")
        assert ok

    def text_of(self, css: str) -> str:
        return str(self.js("const e = document.querySelector(arguments[0]); return e ? e.innerText : '';", css))

    def viewport(self, p: dict | list) -> tuple[float, float]:
        b = self.js("return S.box();")
        x, y = (p["x"], p["y"]) if isinstance(p, dict) else p
        return b["x"] + x, b["y"] + y  # type: ignore[index]

    def resources(self) -> list[str]:
        return list(self.js("return performance.getEntriesByType('resource').map((e) => e.name);") or [])  # type: ignore[arg-type]


def directions(r: Run, place: str, start: str, min_m: float, shot_search: str, shot_route: str) -> dict:
    """Search a place in the top search box, take "Directions to <place>" and route from `start`."""
    s = r.s
    r.wait("return !!document.querySelector('[role=\"combobox\"] input');", what="search box")
    s.type_into('[role="combobox"] input', place)
    r.wait("return [...document.querySelectorAll('[role=\"option\"]')].some((o) => o.innerText.includes(arguments[0]));", place,
           timeout=60, what=f"search result {place!r}")
    r.shot(shot_search)
    r.wait("const o = [...document.querySelectorAll('[role=\"option\"]')].find((o) => S.name(o).startsWith('Directions to ' + arguments[0]));"
           "if (!o) return false; o.dispatchEvent(new MouseEvent('mousedown', {bubbles: true})); return true;", place,
           timeout=30, what="directions option")
    r.wait("return !!document.querySelector('[data-testid=\"directions-panel\"] [data-testid=\"stop-0\"] input');", what="directions panel")
    s.type_into('[data-testid="directions-panel"] [data-testid="stop-0"] input', start)
    r.wait("const o = document.querySelector('[data-testid=\"directions-panel\"] [data-testid=\"stop-0\"] [role=\"option\"]');"
           "if (!o) return false; o.dispatchEvent(new MouseEvent('mousedown', {bubbles: true})); return true;", timeout=30, what="start suggestion")
    r.click_button("Route", exact=True, within='[data-testid="directions-panel"]')
    d = r.wait("const e = document.querySelector('[data-testid=\"route-result\"]'); return e && Number(e.getAttribute('data-distance'));",
               timeout=180, what="route result")
    r.idle(120)
    r.shot(shot_route)
    assert float(d) > min_m, d  # type: ignore[arg-type]
    return {"routeMetres": d}


def session1(r: Run, exp: dict) -> None:
    s = r.s
    r.step("start screen offline", lambda: (r.wait("return !!document.querySelector('[data-testid=\"new-example\"]') && document.body.innerText.includes('Offline, using data on this device');",
                                                   timeout=90, what="start screen"), r.shot("01-start"), None)[2])

    def open_example():
        s.click('[data-testid="new-example"]')
        r.idle(90)
        n = r.js("const m = S.map(); const ids = m.getStyle().layers.filter((l) => l.id.startsWith('u-')).map((l) => l.id);"
                 "return {layers: ids.length, rendered: m.queryRenderedFeatures({layers: ids}).length};")
        assert n["layers"] > 0 and n["rendered"] > 0, n  # type: ignore[index]
        r.shot("02-example-project")
        return n
    r.step("example project opens and layers draw", open_example)

    def identify():
        r.jump([4.3585, 52.0116], 17)
        p = r.js("return S.featurePoint('-fill', 'buildings');")
        assert p, "no isolated building to click"
        s.mouse_click(*r.viewport(p))  # type: ignore[arg-type]
        r.wait("const e = document.querySelector('[data-testid=\"feature-popup\"]'); return e && e.innerText.includes('ID ' + arguments[0]);",
               p["id"], timeout=20, what="identify popup")  # type: ignore[index]
        r.shot("03-identify")
        s.keys("")  # Escape
        return {"featureId": p["id"]}  # type: ignore[index]
    r.step("identify", identify)

    def selection():
        b = r.js("return S.box();")
        # WebDriver moves the pointer in whole pixels: compute the oracle box from the same pixels.
        a = (round(b["x"] + b["width"] * 0.35), round(b["y"] + b["height"] * 0.35))  # type: ignore[index]
        c = (round(b["x"] + b["width"] * 0.6), round(b["y"] + b["height"] * 0.6))  # type: ignore[index]
        x0, y0 = r.js("const p = S.map().unproject([arguments[0], arguments[1]]); return [p.lng, p.lat];", a[0] - b["x"], a[1] - b["y"])  # type: ignore[index,misc]
        x1, y1 = r.js("const p = S.map().unproject([arguments[0], arguments[1]]); return [p.lng, p.lat];", c[0] - b["x"], c[1] - b["y"])  # type: ignore[index,misc]
        s.click('[data-testid="tool-select-box"]')
        s.mouse_drag(a, c)
        r.wait("const e = document.querySelector('[data-testid=\"selection-summary\"]'); return e && e.innerText.includes('selected by box');",
               timeout=30, what="selection summary")
        groups = r.js("return [...document.querySelectorAll('.selection-group h3')].map((h) => h.innerText);")
        ui = {}
        for g in groups:  # type: ignore[union-attr]
            name, _, n = g.rpartition("(")
            if n.endswith(")") and n[:-1].isdigit():
                ui[name.strip()] = int(n[:-1])
        geom = {"type": "Polygon", "coordinates": [[[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]]}
        oracle = {}
        for ds, title in {"osm.buildings": "Buildings", "osm.water": "Water bodies", "osm.pois": "Shops and amenities"}.items():
            ids = s.invoke("query_features", {"query": {"datasetLogicalId": ds, "geometry": geom, "predicate": "intersects"}})["ids"]  # type: ignore[index]
            if ids:
                oracle[title] = len(ids)
        r.shot("04-selection")
        s.keys("")
        assert ui == oracle, f"UI {ui} != engine {oracle}"
        return {"ui": ui, "engine": oracle}
    r.step("box selection equals the engine query", selection)

    r.step("search and directions (routing worker)",
           lambda: directions(r, "Stadhuis Delft", "52.0067, 4.3563", 300, "05-search", "06-directions"))

    def drive_time():
        r.js("S.setValue(S.labelled('Minutes'), '5');")
        r.click_button("Find reachable area", within='[data-testid="directions-panel"]')
        people = r.wait("const e = document.querySelector('[data-testid=\"reach-population-row\"]'); return e && Number(e.getAttribute('data-people'));",
                        timeout=180, what="reachable area population")
        r.idle()
        r.shot("07-drive-time")
        assert float(people) > 100, people  # type: ignore[arg-type]
        return {"people5min": people}
    r.step("drive-time area with population", drive_time)

    def layers_and_bookmark():
        r.click_button("Browse Data", exact=True)
        r.wait("const i = [...document.querySelectorAll('.catalog-item')].find((e) => e.innerText.includes('Roads and paths'));"
               "return i && !!S.button('Available offline', true, i);", what="roads offline in catalogue")
        r.wait("const i = [...document.querySelectorAll('.catalog-item')].find((e) => e.innerText.includes('Roads and paths'));"
               "const b = S.button('Add to map', true, i); if (!b) return false; b.click(); return true;", what="add roads")
        r.click_button("Move Base data up", exact=True)
        r.js("S.setValue(S.labelled('Buildings opacity'), '40');")
        r.wait("const e = S.labelled('Terrain'); if (!e) return false; e.click(); return e.checked;", what="terrain basemap")
        r.idle()
        assert "bm-hillshade" in r.js("return S.map().getStyle().layers.map((l) => l.id);")  # type: ignore[operator]
        r.click_button("Bookmarks", exact=True)
        r.js("S.setValue(S.labelled('Bookmark name'), 'Oude Kerk');")
        r.click_button("Save current view", exact=True)
        r.js("S.setValue(S.labelled('Project name'), arguments[0]);", PROJECT)
        return None
    r.step("add a layer, reorder, opacity, basemap, bookmark, rename", layers_and_bookmark)

    def measure_and_elevation():
        r.jump([4.3571, 52.0116], 15)
        b = r.js("return S.box();")
        s.click('[data-testid="tool-measure-distance"]')
        q1 = (b["width"] * 0.3, b["height"] * 0.5)  # type: ignore[index]
        q2 = (b["width"] * 0.7, b["height"] * 0.45)  # type: ignore[index]
        s.mouse_click(*r.viewport(q1))
        s.mouse_click(*r.viewport(q2))
        s.keys("")  # Enter
        ll1 = r.js("const p = S.map().unproject(arguments[0]); return [p.lng, p.lat];", list(q1))
        ll2 = r.js("const p = S.map().unproject(arguments[0]); return [p.lng, p.lat];", list(q2))
        expect = vincenty_m(tuple(ll1), tuple(ll2))  # type: ignore[arg-type]
        txt = r.wait("const e = document.querySelector('[data-testid=\"measure-readout\"]'); return e && /Distance [\\d.]+ (m|km)/.test(e.innerText) && e.innerText;",
                     what="distance readout")
        num, unit = str(txt).split("Distance ", 1)[1].split()[:2]
        got = float(num) * (1000 if unit.startswith("km") else 1)
        assert abs(got - expect) / expect < 0.002, f"measured {got} m, geodesic {expect:.2f} m"
        r.shot("08-measure")
        out = {"measuredM": got, "geodesicM": round(expect, 2)}
        e = exp.get("elevation")
        if e:
            r.jump(e["lngLat"], 16)
            s.click('[data-testid="tool-elevation"]')
            r.js("document.querySelector('.maplibregl-canvas').focus();")
            s.keys(" ")
            txt = r.wait("const e = document.querySelector('[data-testid=\"measure-readout\"]'); return e && /Elevation -?\\d+\\.\\d\\d m/.test(e.innerText) && e.innerText;",
                         what="elevation readout")
            z = float(str(txt).split("Elevation ", 1)[1].split(" m")[0])
            assert abs(z - e["m"]) < 0.02, f"app {z} m, independent {e['m']} m"
            out.update(elevationM=z, expectedM=e["m"])
        s.keys("")
        return out
    r.step("measurement and DEM sample against independent values", measure_and_elevation)

    def terrain_3d():
        r.jump([4.3585, 52.0115], 16)
        r.wait("const n = document.querySelector('nav[aria-label=\"Workspace\"]'); const b = n && S.button('Terrain', true, n); if (!b) return false; b.click(); return true;",
               what="Terrain panel")
        r.wait("return !!document.querySelector('[data-testid=\"terrain-panel\"] [data-testid=\"elevation-source\"]');", timeout=30, what="elevation sources")
        r.wait("const t = document.querySelector('[data-testid=\"view3d-toggle\"]'); if (!t || t.disabled) return false; if (!t.checked) t.click(); return t.checked;",
               what="3D toggle")
        r.js("const sel = S.labelled('Terrain source'); if (sel) S.setValue(sel, 'public:copernicus.elevation');")
        r.jump([4.3585, 52.0115], 16, 60, 30)
        st = r.wait("const m = S.map(); const s = m.getStyle(); if (!s.terrain || !s.layers.some((l) => l.id === 'u3d-buildings')) return false;"
                    "const n = m.queryRenderedFeatures({layers: ['u3d-buildings']}).length; return n > 0 && {terrain: s.terrain.source, extruded: n};",
                    timeout=90, what="3D terrain and buildings")
        r.shot("09-terrain-3d")
        r.js("const t = document.querySelector('[data-testid=\"view3d-toggle\"]'); if (t.checked) t.click();")
        r.jump([4.3585, 52.0115], 16)
        return st
    r.step("3D terrain and buildings", terrain_3d)

    def exports():
        projects = s.invoke("list_projects")
        pid = next(p["id"] for p in projects if p["name"] == PROJECT)  # type: ignore[union-attr,index]
        doc = s.invoke("open_project", {"id": pid})["document"]  # type: ignore[index]
        layout = {"id": "linux", "name": "Linux gate", "page": {"preset": "A4", "orientation": "landscape", "widthMm": 297, "heightMm": 210},
                  "map": {"center": [4.3571, 52.0116], "scale": 5000, "bearing": 0, "margins": [20, 10, 15, 10]},
                  "elements": [{"id": "t", "type": "title", "anchor": "topLeft", "xMm": 10, "yMm": 5, "wMm": 200, "hMm": 12, "sizePt": 16, "text": PROJECT},
                               {"id": "n", "type": "northArrow", "anchor": "topRight", "xMm": 14, "yMm": 22, "wMm": 10, "hMm": 16},
                               {"id": "s", "type": "scaleBar", "anchor": "bottomLeft", "xMm": 14, "yMm": 18, "wMm": 50, "hMm": 8},
                               {"id": "a", "type": "attribution", "anchor": "bottomLeft", "xMm": 10, "yMm": 4, "wMm": 270, "hMm": 8}]}
        out = {}
        for fmt, dpi in (("pdf", 150), ("png", 96)):
            res = s.invoke("layout_export", {"projectId": pid, "layoutId": "linux", "request": {"format": fmt, "dpi": dpi, "quality": None, "transparent": False},
                                             "document": {**doc, "layouts": [layout]}, "dir": None, "basemap": None})
            p = Path(res["path"])  # type: ignore[index]
            assert p.is_file() and p.stat().st_size > 1000, res
            out[fmt] = str(p)
        r.facts["exports"] = out
        return out
    r.step("print layout exported to PDF and PNG", exports)

    def jpeg2000():
        # Decision 0002: the OpenJPEG plugin is core, so the installed app reads JPEG2000 itself.
        if not exp.get("jp2"):
            return {"skipped": "no JPEG2000 fixture"}
        rep = s.invoke("ud_probe_paths", {"paths": [exp["jp2"]]})["report"]  # type: ignore[index]
        rasters = rep.get("rasters") or []  # type: ignore[union-attr]
        assert rasters, str(rep)[:400]
        return {"rasters": len(rasters), "driver": rasters[0].get("driver"), "width": rasters[0].get("width")}
    r.step("read a JPEG2000 file (bundled GDAL plugin)", jpeg2000)

    def saved():
        r.wait("const e = document.querySelector('[data-testid=\"save-state\"]'); return e && /^Saved/.test(e.innerText);", timeout=30, what="saved")
        canary = s.js_async("return await fetch(args[0], {cache: 'no-store'}).then(() => 'reached', () => 'blocked');", CANARY, timeout=60)
        assert canary == "blocked", canary
        return {"canary": canary}
    r.step("project saved; a request to the internet fails", saved)


def session2(r: Run, exp: dict) -> None:
    s = r.s

    def reopen():
        r.wait("return document.body.innerText.includes('Recent projects') && !!S.button(arguments[0], true);", PROJECT, timeout=90, what="recent project")
        r.click_button(PROJECT, exact=True)
        r.idle(90)
        got = r.js("return {name: S.labelled('Project name').value, opacity: S.labelled('Buildings opacity').value, terrain: S.labelled('Terrain').checked,"
                   "tree: [...document.querySelectorAll('[aria-label=\"Layer tree, top layer first\"] > li')].map((l) => l.getAttribute('aria-label'))};")
        assert got["name"] == PROJECT and got["opacity"] == "40" and got["terrain"], got  # type: ignore[index]
        # Session 1 added Roads on top and moved Base data up (the drive-time result layer may sit between).
        tree = got["tree"]  # type: ignore[index]
        assert tree[0] == "Roads and paths" and "Base data" in tree, got
        r.click_button("Bookmarks", exact=True)
        r.click_button("Oude Kerk", exact=True)
        r.idle()
        stats = s.invoke("list_projects")
        rev = next(p["revision"] for p in stats if p["name"] == PROJECT)  # type: ignore[union-attr,index]
        assert rev > 1, rev
        r.shot("10-reopened")
        return {**got, "revision": rev}  # type: ignore[dict-item]
    r.step("relaunch and reopen: the saved project is intact", reopen)

    def route_again():
        res = s.invoke("routing_route", {"body": {"stops": [{"lon": 4.3563, "lat": 52.0067}, {"lon": 4.3579, "lat": 52.0116}], "mode": "car", "objective": "fastest"}})
        d = res.get("distanceM") or res.get("summary", {}).get("distanceM")  # type: ignore[union-attr]
        assert d and d > 300, str(res)[:300]
        return {"routeMetres": d}
    r.step("routing works after the relaunch", route_again)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--app", required=True)
    ap.add_argument("--mode", choices=["offline"], default="offline")
    ap.add_argument("--workspace", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--expected", default="{}")
    ap.add_argument("--label", default="")
    a = ap.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    exp = json.loads(a.expected)
    env = dict(os.environ, SOLVOR_WORKSPACE_DIR=str(a.workspace), SOLVOR_NO_TOUR="1")
    if a.mode == "offline":
        env.update(SOLVOR_FORCE_OFFLINE="1", SOLVOR_TEST_SESSION="1")
    mode = f"{a.label}-{a.mode}" if a.label else a.mode
    driver = Driver(env, a.out / f"{mode}-driver.log")
    result: dict = {"mode": a.mode, "app": a.app, "sessions": []}
    try:
        plan = [("session1", session1), ("session2", session2)]
        for name, fn in plan:
            t0 = time.time()
            s = driver.session(a.app)
            run = Run(s, a.out, mode)
            entry: dict = {"session": name, "startup_seconds": round(time.time() - t0, 1)}
            try:
                fn(run, exp)
                entry["pids"] = app_pids()
                entry["maps_from_build_env"] = maps_from_build_env(entry["pids"])
                res = run.resources()
                entry["requests"] = len(res)
                entry["external_requests"] = [u for u in res if not u.startswith(LOCAL) and u != CANARY]
            finally:
                try:
                    s.invoke("plugin:window|close", {"label": "main"}, timeout=20)
                except WebDriverError:
                    pass
                s.close()
                time.sleep(2)
            entry.update(steps=run.steps, screenshots=run.shots, facts=run.facts)
            result["sessions"].append(entry)
    finally:
        driver.stop()
    ok = all(st["ok"] for e in result["sessions"] for st in e["steps"])
    if a.mode == "offline":
        ok = ok and all(not e.get("external_requests") for e in result["sessions"])
    ok = ok and all(not e.get("maps_from_build_env") for e in result["sessions"])
    result["passed"] = ok
    (a.out / f"sessions-{mode}.json").write_text(json.dumps(result, indent=1) + "\n", encoding="utf-8")
    print(json.dumps({"passed": ok, "failed": [st["step"] for e in result["sessions"] for st in e["steps"] if not st["ok"]]}))
    return 0 if ok else 1


def maps_from_build_env(pids: list[int]) -> list[str]:
    """Files the running app mapped from the source checkout or a pixi/conda environment."""
    bad = ("/.pixi/", "/target/release/", "/target/debug/", "/conda", "/miniforge")
    hits: set[str] = set()
    for pid in pids:
        try:
            for ln in Path(f"/proc/{pid}/maps").read_text().splitlines():
                path = ln.split(None, 5)[5] if len(ln.split(None, 5)) > 5 else ""
                if any(b in path for b in bad):
                    hits.add(path)
        except OSError:
            continue
    return sorted(hits)


if __name__ == "__main__":
    raise SystemExit(main())
