# 0008 — Desktop shell: Tauri 2 and the system webview

**Status:** Accepted for Windows (WebView2). Linux (WebKitGTK) is covered by
[0026](0026-linux-desktop.md); macOS (WKWebView) is pending · 2026-11-19

## Decision

- **Tauri 2.12** with the **system webview**. On Windows, WebView2 157 renders WebGL2 through
  ANGLE/D3D11 (RTX 5060). There was **no webview blocker**, so the bundled-Chromium fallback was
  not triggered on Windows.
- **Local binary transfer:** a custom `solvor://` protocol (`http://solvor.localhost` on
  Windows):
  - `pack/<id>` serves **verified** local bytes with HTTP Range semantics. Responses are capped
    at 16 MiB, return 206/416, include ETag, and resolve by manifest ID.
  - `tiles/<layer>/{z}/{x}/{y}.png` renders native raster tiles.
  - `bench/<n>` serves benchmark payloads.
- **Raster display path:** the shell renders Web Mercator PNG tiles with GDAL, from
  verified local files offline or `/vsicurl/` byte ranges online. DEM tiles are Terrain-RGB
  encoded. This path was chosen because:
  - the browser COG library (`maplibre-cog-protocol` 0.10) **only displays EPSG:3857 COGs**,
    and our sources are UTM (Sentinel-2) and EPSG:4326 (Copernicus DEM);
  - the Copernicus DEM and GCP Sentinel buckets **send no CORS headers** and WorldPop ignores
    Range (see 0010).
  Vector PMTiles load directly in the webview (online via ranges, offline via `pack/`).
- **MapLibre 6** loads its worker as a separate ES module, so the app passes the bundled URL to
  `setWorkerUrl()`.
- **Offline enforcement:**
  1. The transport refuses network sources in offline mode (TypeScript and Rust).
  2. GDAL network access is disabled.
  3. The proof also blocks the webview at process level with WebView2 switches (dead proxy
     plus `--host-resolver-rules` failing all DNS except localhost). This is a no-admin
     stand-in for an OS firewall rule.

  The offline canary request fails ("Failed to fetch") and no external host appears in the
  request log.
- **Packaging:** an NSIS **per-user** installer (no admin). The core GDAL closure sits next to
  the executable, with GDAL data and `proj.db` under `native/share`. The WebView2 bootstrapper
  is the default. The offline installer variant (embedded runtime) is a Phase 8 option. Tauri's
  `signCommand` signs the binaries and the installer with Authenticode (SHA-256 with an RFC 3161
  timestamp). Phase 0 uses a self-signed **test** certificate, kept outside the repo and not
  trusted by Windows.

## Evidence (measured by `pixi run bench`; `.build/evidence/proofs/shell-proof.json`, `installer.json`)

Three runs each on Windows 11, 1600×900 at DPR 1, on a 120 Hz display:

| Metric | Online | Offline | Provisional budget |
| --- | --- | --- | --- |
| Process start → first rendered map (median / max) | 501 / 997 ms | 493 / 523 ms | ≤ 5 s cold start |
| 2D pan/zoom frame p95 | 8.4 ms | 8.4 ms | ≤ 25 ms |
| 3D terrain + 4,126 extrusions orbit, frame p95 | 8.4 ms | 8.4 ms | ≤ 40 ms |
| Linked split view, frame p95 | 8.4 ms | 8.4 ms | ≤ 40 ms |
| Main-thread stalls > 150 ms | 0 | 0 | 0 |
| Private memory (process tree), 2D | 297 MiB | 296 MiB | ≤ 650 MiB |
| Private memory, 3D / split peak (all runs) | ≤ 1,030 MiB | ≤ 1,093 MiB | ≤ 1.2 GiB |
| Local protocol throughput | 8 MiB requests: 181 MiB/s; 1 MiB: 129–143 MiB/s; 64 KiB: 1.25 ms per request | pack ranges: 152 MiB/s | — |
| Native tile render | about 1.1 s per tile (us-west-2 ranges) | 35 ms per tile | — |

Other results:

- The terrain probe at Piazzale Michelangelo reads 103.1 m (expected 60–140 m) online and
  offline.
- The split view converges to zero offset with no feedback loop: 363 updates applied and 363
  echoes suppressed by the origin tag.
- After unlinking, the panes navigate independently.
- **Installer:** 30.7 MiB, installed 125 MiB in 145 files. It installs per-user in 2.5 s.
- **Installed app:** passes the online and offline proofs with PATH limited to Windows system
  directories. The silent uninstall leaves 0 residual files.

Frame times are vsync-capped (120 Hz), so they show the budget is met, not how much headroom
remains. Headroom measurement (vsync off, a slower GPU) belongs to the Phase 1 profile.

## Risks recorded

- **Memory does not return to the 2D baseline after leaving 3D or split view:** about 900 MiB
  at the end versus 297 MiB in 2D. Phase 5 must release terrain/extrusion GPU resources and
  re-measure. Workload: `tests/proofs/shell_proof.py`.
- Online native tiles against far-away buckets are slow (about 1.1 s per tile). Mitigations:
  a GDAL block cache, tile cache, prefetch and a CDN-published preview derivative (0010).
- Not verified: keyboard shortcuts and screen-reader output in the webview (manual check,
  Phase 1), and Linux/macOS webviews.
