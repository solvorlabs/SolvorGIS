"""Toolchain proof: load Linux-built Valhalla graph tiles in the packaged routing worker
and check route, optimize, matrix and isochrone answers against the independent oracle.

    pixi run python tests/proofs/routing_proof.py

Requires workers/routing/dist/<triple>/ (workers/routing/build.py) and .build/graphs/
(pipelines/public-data/build_graphs.py). Writes .build/evidence/proofs/routing-proof.json.
"""

from __future__ import annotations

import json
import math
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from toolenv import ROOT, target_triple, write_json  # noqa: E402

GRAPHS = ROOT / ".build" / "graphs"
ORACLE = json.loads((ROOT / "fixtures/small/osm/synthetic-restrictions.expected.json").read_text())
EVIDENCE = ROOT / ".build" / "evidence" / "proofs" / "routing-proof.json"


def worker_exe() -> Path:
    name = "solvor-routing-worker.exe" if sys.platform == "win32" else "solvor-routing-worker"
    return ROOT / "workers" / "routing" / "dist" / target_triple() / "bin" / name


class Worker:
    def __init__(self, graph: str):
        cfg = json.loads((GRAPHS / graph / "valhalla.json").read_text())
        cfg["mjolnir"]["tile_extract"] = str(GRAPHS / graph / "tiles.tar")
        cfg["mjolnir"]["tile_dir"] = str(GRAPHS / graph / "tiles-not-used")
        cfg["mjolnir"]["admin"] = ""
        cfg["mjolnir"]["timezone"] = ""
        cfg["mjolnir"].pop("traffic_extract", None)
        path = GRAPHS / graph / "worker-config.json"
        path.write_text(json.dumps(cfg))
        self.t0 = time.time()
        self.p = subprocess.Popen([str(worker_exe()), str(path)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE, text=True, encoding="utf-8")
        self.ready = json.loads(self.p.stdout.readline())
        self.ready["spawn_to_ready_ms"] = round((time.time() - self.t0) * 1000, 1)
        self.n = 0

    def call(self, action: str, request: dict) -> dict:
        self.n += 1
        self.p.stdin.write(json.dumps({"id": str(self.n), "action": action, "request": request}) + "\n")
        self.p.stdin.flush()
        return json.loads(self.p.stdout.readline())

    def close(self) -> None:
        self.p.stdin.close()
        self.p.wait(timeout=10)


def loc(name: str) -> dict:
    lon, lat = ORACLE["nodes"][name]
    return {"lon": lon, "lat": lat}


def decode_polyline6(s: str) -> list[tuple[float, float]]:
    coords, idx, lat, lon = [], 0, 0, 0
    while idx < len(s):
        for which in (0, 1):
            shift = result = 0
            while True:
                b = ord(s[idx]) - 63
                idx += 1
                result |= (b & 0x1F) << shift
                shift += 5
                if b < 0x20:
                    break
            d = ~(result >> 1) if result & 1 else result >> 1
            if which == 0:
                lat += d
            else:
                lon += d
        coords.append((lon / 1e6, lat / 1e6))
    return coords


def metres(a: tuple[float, float], b: tuple[float, float]) -> float:
    lat = math.radians((a[1] + b[1]) / 2)
    return math.hypot((a[0] - b[0]) * 111_320 * math.cos(lat), (a[1] - b[1]) * 111_132)


def passes(shape: list[tuple[float, float]], node: str, tol_m: float = 15.0) -> bool:
    p = tuple(ORACLE["nodes"][node])
    return min(metres(c, p) for c in shape) <= tol_m


def point_in_polygon(pt: tuple[float, float], ring: list[list[float]]) -> bool:
    x, y = pt
    inside = False
    for i in range(len(ring)):
        x1, y1 = ring[i][:2]
        x2, y2 = ring[(i + 1) % len(ring)][:2]
        if (y1 > y) != (y2 > y) and x < (x2 - x1) * (y - y1) / (y2 - y1) + x1:
            inside = not inside
    return inside


def route(w: Worker, a: str, b: str, costing: str, shortest: bool = False) -> dict:
    req = {"locations": [loc(a), loc(b)], "costing": costing, "units": "kilometers",
           "directions_options": {"narrative": False}}
    if shortest:
        req["costing_options"] = {costing: {"shortest": True}}
    return w.call("route", req)


def summarize_route(r: dict) -> dict:
    if not r["ok"]:
        return {"ok": False, "error": r["error"]}
    leg = r["result"]["trip"]["legs"][0]
    return {"ok": True, "distance_m": round(leg["summary"]["length"] * 1000, 1),
            "time_s": round(leg["summary"]["time"], 1), "shape": decode_polyline6(leg["shape"]),
            "elapsed_ms": r.get("elapsed_ms")}


def synthetic_cases(w: Worker) -> list[dict]:
    cases = []

    def add(name, ok, **detail):
        cases.append({"case": name, "passed": bool(ok), **detail})

    def close(a, b, rel=0.03):
        return a is not None and b is not None and abs(a - b) <= rel * b

    exp = {k: v["result"] for k, v in ORACLE["routes"].items()}

    fast = summarize_route(route(w, "A", "B", "auto"))
    short = summarize_route(route(w, "A", "B", "auto", shortest=True))
    add("fastest_A_B_auto_via_primary", fast["ok"] and close(fast["distance_m"], exp["fastest_A_B_auto"]["distance_m"])
        and passes(fast["shape"], "C") and passes(fast["shape"], "D"),
        got_m=fast.get("distance_m"), expected_m=exp["fastest_A_B_auto"]["distance_m"], time_s=fast.get("time_s"))
    add("shortest_A_B_auto_direct", short["ok"] and close(short["distance_m"], exp["shortest_A_B_auto"]["distance_m"])
        and not passes(short["shape"], "C"),
        got_m=short.get("distance_m"), expected_m=exp["shortest_A_B_auto"]["distance_m"], time_s=short.get("time_s"))
    add("distance_vs_time_objectives_differ", fast["ok"] and short["ok"] and fast["distance_m"] > short["distance_m"]
        and fast["time_s"] < short["time_s"], fastest=(fast.get("distance_m"), fast.get("time_s")),
        shortest=(short.get("distance_m"), short.get("time_s")))

    for key, a, b, costing, via in (
        ("oneway_E_F_auto", "E", "F", "auto", None),
        ("oneway_F_E_auto", "F", "E", "auto", ["H", "G"]),
        ("oneway_F_E_pedestrian", "F", "E", "pedestrian", None),
        ("turn_J_L_auto", "J", "L", "auto", ["M"]),
        ("turn_J_L_pedestrian", "J", "L", "pedestrian", ["K"]),
        ("mode_P_Q_pedestrian", "P", "Q", "pedestrian", None),
        ("mode_P_Q_bicycle", "P", "Q", "bicycle", ["R", "S"]),
    ):
        r = summarize_route(route(w, a, b, costing))
        ok = r["ok"] and close(r["distance_m"], exp[key]["distance_m"]) and all(passes(r["shape"], v) for v in via or [])
        add(key, ok, got_m=r.get("distance_m"), expected_m=exp[key]["distance_m"], via=via, error=r.get("error"))

    turn = summarize_route(route(w, "J", "L", "auto"))
    add("turn_restriction_blocks_left_at_K", turn["ok"] and not (passes(turn["shape"], "K", 5)
                                                                 and passes(turn["shape"], "L")
                                                                 and not passes(turn["shape"], "M")))

    island = route(w, "A", "U", "auto")
    add("unreachable_island_reports_no_path", not island["ok"], error=island.get("error"))
    far = ORACLE["coverage"]["outside_lonlat"]
    cov = w.call("route", {"locations": [loc("A"), {"lon": far[0], "lat": far[1]}], "costing": "auto"})
    add("outside_graph_coverage_reports_error", not cov["ok"], error=cov.get("error"))

    m = w.call("matrix", {"sources": [loc("A"), loc("E")], "targets": [loc("B"), loc("F")], "costing": "auto",
                          "units": "kilometers"})
    got = None
    if m["ok"]:
        s2t = m["result"]["sources_to_targets"]
        if isinstance(s2t, dict):  # concise format
            got = [[None if d is None else round(d * 1000, 1) for d in row] for row in s2t["distances"]]
        else:
            got = [[None if c.get("distance") is None else round(c["distance"] * 1000, 1) for c in row] for row in s2t]
    expm = ORACLE["matrix_auto"]["distance_m"]
    ok = got is not None and all(
        (g is None and e is None) or (g is not None and e is not None and close(g, e))
        for gr, er in zip(got, expm) for g, e in zip(gr, er))
    add("matrix_order_and_unreachable_cells", ok, got_m=got, expected_m=expm, elapsed_ms=m.get("elapsed_ms"))

    o = w.call("optimized_route", {"locations": [loc(n) for n in ORACLE["optimized_auto"]["input"]],
                                   "costing": "auto", "units": "kilometers"})
    order = None
    if o["ok"]:
        names = ORACLE["optimized_auto"]["input"]
        order = [names[l["original_index"]] for l in o["result"]["trip"]["locations"]]
    add("optimized_route_preserves_endpoints", order == ORACLE["optimized_auto"]["expected"], got=order,
        expected=ORACLE["optimized_auto"]["expected"])

    # Isochrone polygons are grid-contoured approximations: test robust interior/exterior
    # points and record how far short of the exact reach the boundary falls.
    a, c = ORACLE["nodes"]["A"], ORACLE["nodes"]["C"]
    ac_mid = ((a[0] + c[0]) / 2, (a[1] + c[1]) / 2)
    for key, contour, exact_reach_m in (("time_minutes_0_5", {"time": 0.5}, 0.5 * 60 * 100 / 3.6),
                                        ("distance_km_0_8", {"distance": 0.8}, 800.0)):
        iso = w.call("isochrone", {"locations": [loc("A")], "costing": "auto", "contours": [contour],
                                   "polygons": True, "generalize": 0})
        detail: dict = {}
        ok = iso["ok"]
        if ok:
            geom = iso["result"]["features"][0]["geometry"]
            rings = [geom["coordinates"][0]] if geom["type"] == "Polygon" else [p[0] for p in geom["coordinates"]]
            inside = lambda pt: any(point_in_polygon(pt, r) for r in rings)  # noqa: E731
            # walk A->C->D in 5 m steps until the first point outside the polygon
            path = [tuple(ORACLE["nodes"][n]) for n in ("A", "C", "D")]
            reach = 0.0
            for p0, p1 in zip(path, path[1:]):
                seg = metres(p0, p1)
                steps = int(seg // 5)
                stop = False
                for i in range(1, steps + 1):
                    t = i / steps
                    pt = (p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t)
                    if not inside(pt):
                        stop = True
                        break
                    reach += seg / steps
                if stop:
                    break
            detail = {"ac_midpoint_inside": inside(ac_mid), "D_outside": not inside(tuple(ORACLE["nodes"]["D"])),
                      "B_outside": not inside(tuple(ORACLE["nodes"]["B"])), "polygon_reach_m": round(reach, 1),
                      "exact_reach_m": round(exact_reach_m, 1),
                      "reach_shortfall_m": round(exact_reach_m - reach, 1)}
            ok = detail["ac_midpoint_inside"] and detail["D_outside"] and detail["B_outside"]
        add(f"isochrone_polygon_{key}", ok, **detail, error=iso.get("error"))

        # Exact service area: edge expansion with per-edge durations/distances.
        exp_req = {"action": "isochrone", "locations": [loc("A")], "costing": "auto", "contours": [contour],
                   "expansion_properties": ["duration", "distance", "edge_status"], "skip_opposites": True}
        ex = w.call("expansion", exp_req)
        reached: dict = {}
        if ex["ok"]:
            limit_key, limit = ("duration", 30.0) if "time" in contour else ("distance", 800.0)
            for f in ex["result"]["features"]:
                coords = f["geometry"]["coordinates"]
                val = f["properties"].get(limit_key)
                if val is None or val > limit:
                    continue
                end = tuple(coords[-1])
                for n in ("A", "B", "C", "D"):
                    if metres(end, tuple(ORACLE["nodes"][n])) <= 5:
                        reached[n] = True
        spec = ORACLE["isochrone_auto"][key]
        ok = ex["ok"] and all(reached.get(n) for n in spec["inside"]) and not any(reached.get(n) for n in spec["outside"])
        add(f"service_area_edges_{key}", ok, reached=sorted(reached), expected_inside=spec["inside"],
            expected_outside=spec["outside"], error=ex.get("error"))
    return cases


def delft_cases(w: Worker) -> list[dict]:
    # Delft station -> Oude Kerk -> Nieuwe Kerk (OSM extract; no oracle, sanity + timings)
    pts = [{"lon": 4.3563, "lat": 52.0067}, {"lon": 4.3553, "lat": 52.0127}, {"lon": 4.3608, "lat": 52.0122}]
    out = []
    for costing in ("auto", "pedestrian", "bicycle"):
        times = []
        r = None
        for _ in range(20):
            r = w.call("route", {"locations": [pts[0], pts[2]], "costing": costing, "units": "kilometers"})
            times.append(r.get("elapsed_ms", 0))
        times.sort()
        straight = metres((pts[0]["lon"], pts[0]["lat"]), (pts[2]["lon"], pts[2]["lat"]))
        dist = r["result"]["trip"]["summary"]["length"] * 1000 if r["ok"] else None
        out.append({"case": f"delft_route_{costing}", "passed": bool(r["ok"] and dist >= straight),
                    "distance_m": dist, "straight_line_m": round(straight, 1),
                    "warm_p50_ms": times[len(times) // 2], "warm_p95_ms": times[int(len(times) * 0.95) - 1]})
    m = w.call("matrix", {"sources": pts, "targets": pts, "costing": "pedestrian"})
    out.append({"case": "delft_matrix_3x3", "passed": m["ok"], "elapsed_ms": m.get("elapsed_ms")})
    iso = w.call("isochrone", {"locations": [pts[0]], "costing": "pedestrian", "contours": [{"time": 5}],
                               "polygons": True})
    out.append({"case": "delft_isochrone_walk_5min", "passed": iso["ok"], "elapsed_ms": iso.get("elapsed_ms")})
    return out


def main() -> int:
    exe = worker_exe()
    if not exe.exists() or not (GRAPHS / "synthetic" / "tiles.tar").exists():
        print("routing worker or graphs not built; see docstring")
        return 2
    version = json.loads(subprocess.check_output([str(exe), "--version"], text=True))
    w = Worker("synthetic")
    syn = synthetic_cases(w)
    ready_syn = w.ready
    w.close()
    w = Worker("delft")
    delft = delft_cases(w)
    ready_delft = w.ready
    w.close()
    allc = syn + delft
    evidence = {"worker": version, "target": target_triple(), "graph_builder": "linux container (see graph-build.json)",
                "ready": {"synthetic": ready_syn, "delft": ready_delft},
                "passed": all(c["passed"] for c in allc),
                "cases": allc}
    write_json(EVIDENCE, evidence)
    for c in allc:
        print(("PASS " if c["passed"] else "FAIL ") + c["case"], {k: v for k, v in c.items() if k not in ("case", "passed")})
    return 0 if evidence["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
