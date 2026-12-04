"""Write the results tables into benchmarks/README.md (between the results markers)."""
from __future__ import annotations

from pathlib import Path

from .common import BENCH

START, END = "<!-- results:start -->", "<!-- results:end -->"


def _v(x, unit: str = "") -> str:
    if x is None:
        return "–"
    if isinstance(x, float):
        x = f"{x:,.1f}" if abs(x) < 1000 else f"{x:,.0f}"
    elif isinstance(x, int):
        x = f"{x:,}"
    return f"{x}{(' ' + unit) if unit else ''}"


def _table(head: list[str], rows: list[list]) -> str:
    out = ["| " + " | ".join(head) + " |", "| " + " | ".join("---" if i == 0 else "---:" for i in range(len(head))) + " |"]
    out += ["| " + " | ".join(str(c) for c in r) + " |" for r in rows]
    return "\n".join(out)


def _err(d) -> str | None:
    if not isinstance(d, dict):
        return None
    for k in ("error", "missing", "skipped"):
        if k in d:
            return f"*{k}: {str(d[k]).splitlines()[0][:200]}*"
    return None


def machine(res: dict) -> str:
    m, c = res["machine"], res["machine"]["calibration"]
    rows = [["CPU", m["cpu"]], ["Logical cores", m["logicalCores"]], ["Memory", _v(m["ramGiB"], "GiB")], ["GPU", m.get("gpu") or "–"],
            ["OS", m["os"]], ["Calibration, one core (`cpuSingleMs`)", _v(c["cpuSingleMs"], "ms")],
            ["Calibration, all cores", f"{_v(c['cpuMultiMs'], 'ms')} ({c['parallelSpeedup']}× parallel speed-up)"],
            ["Memory copy", _v(c["memCopyGiBs"], "GiB/s")], ["Disk write / read (512 MiB, sequential)", f"{c['diskWriteMiBs']:,} / {c['diskReadMiBs']:,} MiB/s"]]
    return _table(["Machine", "Value"], rows)


def size(d: dict) -> str:
    if (e := _err(d)):
        return e
    rel = d.get("release") or {}
    rows = []
    for k, label in (("windowsInstaller", "Windows installer"), ("windowsOfflineInstaller", "Windows offline installer (with WebView2)"),
                     ("linuxDeb", "Linux .deb"), ("linuxAppImage", "Linux AppImage")):
        f = rel.get(k)
        if f:
            extra = f" (installed {f['installedMiB']} MiB)" if f.get("installedMiB") else ""
            rows.append([label, f"{f['MiB']} MiB{extra}"])
    iw = d.get("installedWindows")
    if isinstance(iw, dict) and "installedMiB" in iw:
        rows.append(["Windows, installed", f"{iw['installedMiB']} MiB ({iw['files']:,} files; app {iw['withoutDataMiB']} MiB + built-in data {iw['builtInDataMiB']} MiB); installs in {iw['installSeconds']} s"])
    b = d.get("binaries") or {}
    for k, label in (("solvor-desktop", "Desktop executable"), ("solvor-web-api", "Server executable"), ("routingWorkerWithLibraries", "Routing worker with its libraries")):
        if b.get(k) is not None:
            rows.append([label, f"{b[k]} MiB"])
    nb = b.get("nativeBundle")
    if nb:
        rows.append(["Native GIS bundle (GDAL, PROJ, GEOS, Cairo…)", f"{nb['MiB']} MiB: {nb['libraries']} libraries {nb['librariesMiB']} MiB, GDAL data {nb['gdalDataMiB']} MiB, proj.db {nb['projDbMiB']} MiB"])
    w = d.get("webApp") or {}
    if "totalMiB" in w:
        il = w["initialLoad"]
        rows.append(["Web app, all files", f"{w['totalMiB']} MiB ({w['totalGzipMiB']} MiB gzip)"])
        rows.append(["Web app, code loaded before the map", f"{il['KiB']} KiB ({il['gzipKiB']} KiB gzip, {il['files']} files)"])
    for s in rel.get("server") or []:
        rows.append([f"Server bundle ({s['file']})", f"{s['MiB']} MiB"])
    for s in rel.get("toolPacks") or []:
        rows.append([f"Tool pack ({s['file']})", f"{s['MiB']} MiB"])
    for ds in d.get("dataSets") or []:
        parts = ", ".join(f"{k} {v}" for k, v in list(ds["largestParts"].items())[:4])
        rows.append([f"Data set {ds['dataSet']}", f"{ds['MiB']} MiB ({parts} MiB)"])
    for p in d.get("regionPacks") or []:
        rows.append([f"Region pack: {p.get('region') or p['file']}", f"{p['MiB']} MiB"])
    if d.get("website", {}).get("MiB") is not None:
        rows.append(["Website (static build)", f"{d['website']['MiB']} MiB, {d['website']['pages']} pages"])
    for k, v in (d.get("video") or {}).items():
        rows.append([f"Video {k}", f"{v} MiB"])
    if rel.get("folderMiB"):
        rows.append([f"Release folder {d['version']}", f"{rel['folderMiB']} MiB"])
    return _table(["Artifact", "Size"], rows)


def engine(d: dict, cal: float) -> str:
    if (e := _err(d)):
        return e
    parts = []
    pe = d.get("printExport") or {}
    if (e := _err(pe)):
        parts.append(e)
    else:
        rows = []
        for mode, x in pe.items():
            if not isinstance(x, dict) or "seconds" not in x:
                continue
            what = x.get("pixels") and f"{x['pixels']} ({x['megapixels']} MP)" or (f"PDF {x.get('pdfMiB')} MiB, SVG {x.get('svgMiB')} MiB" if x.get("pdfMiB") else "")
            rows.append([mode, what, _v(x["seconds"], "s"), _v(x.get("peakMemoryMiB"), "MiB")])
        parts.append(_table(["Print / export", "Output", "Time", "Peak memory"], rows))
    hj = d.get("heavyJobs")
    if hj:
        if (e := _err(hj)):
            parts.append(e)
        else:
            rows = [[k, _v(x["medianSeconds"], "s"), _v(x["maxSeconds"], "s"), x["runs"], _v(round(x["medianSeconds"] * 1000 / cal, 1))] for k, x in hj.items()]
            parts.append(_table(["Heavy job (synthetic input)", "Median", "Max", "Runs", "Normalised (median / cpuSingleMs)"], rows))
    return "\n\n".join(parts)


def _lat_rows(d: dict, cal: float, label: dict | None = None) -> list[list]:
    rows = []
    for k, x in (d or {}).items():
        name = (label or {}).get(k, k)
        if "error" in x:
            rows.append([name, f"*error: {x['error'][:90]}*", "", "", ""])
        else:
            rows.append([name, _v(x["p50"], "ms"), _v(x["p95"], "ms"), x["n"], _v(round(x["p50"] / cal, 2))])
    return rows


def api(d: dict, cal: float) -> str:
    if (e := _err(d)):
        return e
    s = d.get("server", {})
    mem = lambda m: f"{m['rssMiB']} MiB (private {m['privateMiB']} MiB)" if m else "–"  # noqa: E731
    out = [_table(["Server", "Value"], [["Start-up to first answer", _v(s.get("startupMs"), "ms")], ["Memory when idle", mem(s.get("memoryIdle"))],
                                       ["Memory after latency, import and job runs", mem(s.get("memoryBeforeLoad"))],
                                       ["Memory after the throughput runs", mem(s.get("memoryAfterAll"))],
                                       ["Peak resident memory", _v((s.get("memoryAfterAll") or {}).get("peakRssMiB"), "MiB")]])]
    head = ["Operation", "p50", "p95", "Runs", "Normalised p50"]
    out.append("**Latency (warm)**\n\n" + _table(head, _lat_rows(d.get("latencyMs"), cal)))
    out.append("**Imports (upload to layer ready)**\n\n" + _table(head, _lat_rows(d.get("importMs"), cal)))
    out.append("**Analysis jobs (submit to finished)**\n\n" + _table(head, _lat_rows(d.get("jobsMs"), cal)))
    t = d.get("throughput") or {}
    rows = [[kind, x["clients"], _v(x["requestsPerSecond"]), _v(x["p50ms"], "ms"), _v(x["p95ms"], "ms"), x["errors"]]
            for kind, xs in t.items() for x in xs]
    out.append("**Throughput**\n\n" + _table(["Requests", "Concurrent clients", "Requests / s", "p50", "p95", "Errors"], rows))
    return "\n\n".join(out)


def web(d: dict) -> str:
    if (e := _err(d)):
        return e
    rows = []
    for prof, x in (d.get("coldLoad") or {}).items():
        rows.append([prof, _v(x["mapReadyMs"]["p50"], "ms"), _v(x["mapReadyMs"]["p95"], "ms"), _v(x["firstContentfulPaintMs"].get("p50"), "ms"),
                     _v(x["ttfbMs"].get("p50"), "ms"), _v(x["transferMiB"]["p50"], "MiB"), _v(x["requests"]["p50"]), _v(x["jsHeapUsedMiB"]["p50"], "MiB"), x["runs"]])
    out = ["**Cold first load (cache off) to map ready**\n\n" + _table(["Network", "Map ready p50", "p95", "First paint", "First byte", "Transferred", "Requests", "JS heap", "Runs"], rows)]
    w = d.get("warmLoadMs") or {}
    f2, f3 = d.get("frames2d") or {}, d.get("frames3d") or {}
    ah = d.get("afterInteractions") or {}
    rows = [["Warm reload (cache on) to map ready", f"p50 {_v(w.get('p50'), 'ms')}, p95 {_v(w.get('p95'), 'ms')}"],
            ["Frames, 2D pan and zoom", f"{_v(f2.get('fps'))} fps, frame p50 {_v(f2.get('frameMsP50'), 'ms')}, p95 {_v(f2.get('frameMsP95'), 'ms')}, {f2.get('framesOver50ms', '–')} frames over 50 ms"],
            ["Frames, 3D orbit with buildings", f"{_v(f3.get('fps'))} fps, frame p50 {_v(f3.get('frameMsP50'), 'ms')}, p95 {_v(f3.get('frameMsP95'), 'ms')}, {f3.get('framesOver50ms', '–')} frames over 50 ms"],
            ["Identify (click to popup)", f"p50 {_v((d.get('identifyMs') or {}).get('p50'), 'ms')}, p95 {_v((d.get('identifyMs') or {}).get('p95'), 'ms')}"],
            ["Place search (typing to results)", f"p50 {_v((d.get('searchMs') or {}).get('p50'), 'ms')}, p95 {_v((d.get('searchMs') or {}).get('p95'), 'ms')}"],
            ["Basemap switch (click to map idle)", f"p50 {_v((d.get('basemapSwitchMs') or {}).get('p50'), 'ms')}, p95 {_v((d.get('basemapSwitchMs') or {}).get('p95'), 'ms')}"],
            ["JS heap after all interactions", f"{_v(ah.get('jsHeapUsedMiB'), 'MiB')} used of {_v(ah.get('jsHeapTotalMiB'), 'MiB')}, {_v(ah.get('domNodes'))} DOM nodes"]]
    code = d.get("code") or {}
    if code.get("initialLoad"):
        rows.append(["Code loaded before the map", f"{code['initialLoad']['gzipKiB']} KiB gzip"])
    if d.get("error"):
        rows.append(["Note", "*the browser run reported an error; see the results file*"])
    out.append(_table(["Measure", "Result"], rows))
    return "\n\n".join(out)


def desktop(d: dict) -> str:
    if (e := _err(d)):
        return e
    st = d.get("startup") or {}
    ms = st.get("ms") or {}
    mem = st.get("memoryAtStartScreenMiB") or {}
    rows = [["Cold start to the start screen", f"p50 {_v(ms.get('p50'), 'ms')}, p95 {_v(ms.get('p95'), 'ms')}, max {_v(ms.get('max'), 'ms')} ({st.get('completed', '–')}/{st.get('runs', '–')} launches)"],
            ["Memory at the start screen", f"p50 {_v(mem.get('p50'), 'MiB')}"]]
    for k, label in (("memory_project2d_MiB", "Memory, example project in 2D"), ("memory_project3d_MiB", "Memory, example project in 3D"),
                     ("memory_after3d_MiB", "Memory after leaving 3D"), ("openExampleMs", "Open the example project")):
        if d.get(k) is not None:
            rows.append([label, _v(d[k], "ms" if k.endswith("Ms") else "MiB")])
    for k, label in (("frames2d", "Frames, 2D pan/zoom trace"), ("frames3d", "Frames, 3D trace")):
        f = d.get(k)
        if isinstance(f, dict):
            rows.append([label, f"frame p50 {_v(f.get('p50'), 'ms')}, p95 {_v(f.get('p95'), 'ms')}, {f.get('longTasksOver150', '–')} main-thread stalls over 150 ms"])
    for k, label in (("identifyMs", "Identify (click to popup)"), ("lookupMs", "Place lookup (warm)")):
        f = d.get(k)
        if isinstance(f, dict):
            rows.append([label, f"p50 {_v(f.get('p50'), 'ms')}, p95 {_v(f.get('p95'), 'ms')}"])
    return _table(["Measure", "Result"], rows)


def markdown(res: dict, results_file: Path) -> str:
    cal = res["machine"]["calibration"]["cpuSingleMs"]
    rel = results_file.relative_to(BENCH).as_posix()
    head = (f"Measured on **{res['date']}**, Solvor GIS **{res['version']}** (commit `{res.get('commit')}`), "
            f"{'quick run' if res.get('quick') else 'full run'} in {round(res.get('totalSeconds', 0) / 60, 1)} minutes. "
            f"Raw numbers: [`{rel}`]({rel}). Normalised values divide a time by this machine's `cpuSingleMs` "
            f"({cal} ms), so they can be compared between machines.")
    sec = [head, "### Machine\n\n" + machine(res)]
    titles = {"size": "Size", "engine": "Engine (synthetic workloads)", "api": "Server and engine through the API (example data set)",
              "web": "Web app (Microsoft Edge, 1440 × 900)", "desktop": "Desktop app (Windows)"}
    for k, title in titles.items():
        if k not in res:
            continue
        body = {"size": lambda: size(res[k]), "engine": lambda: engine(res[k], cal), "api": lambda: api(res[k], cal),
                "web": lambda: web(res[k]), "desktop": lambda: desktop(res[k])}[k]()
        sec.append(f"### {title}\n\n{body}")
    return "\n\n".join(sec)


def write_readme(res: dict, results_file: Path) -> None:
    readme = BENCH / "README.md"
    text = readme.read_text(encoding="utf-8") if readme.exists() else f"# Benchmarks\n\n{START}\n{END}\n"
    if START not in text:
        text = text.rstrip() + f"\n\n## Results\n\n{START}\n{END}\n"
    a, rest = text.split(START, 1)
    _, b = rest.split(END, 1)
    readme.write_text(f"{a}{START}\n{markdown(res, results_file)}\n{END}{b}", encoding="utf-8")
