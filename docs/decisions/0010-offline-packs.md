# 0010 — Download pack model and source delivery paths

**Status:** Accepted (design and measured sources) · 2026-11-19

## Pack types

| Pack | Contents | Signed by | Example from Phase 0 |
| --- | --- | --- | --- |
| Native core | GDAL/PROJ/GEOS closure, GDAL data, `proj.db` | installer signature | `apps/desktop/src-tauri/native/bundle-manifest.json` |
| Tool pack | optional native tools with their own runtime | separate tool-pack signature; never executed because a project references it | Arrow/Parquet plugin set; GRASS hydrology installer; routing worker bundle |
| Data pack | tiles, COGs, graphs, search indexes, CRS grids, snapshots | Solvor manifest signature (Ed25519) | `offline-pack.json` used by the shell proof; `fixtures/large/manifest.json` |

Every entry records an ID, path, byte size, SHA-256, licence, attribution, coverage and
timestamp. Verification happens **before** use: the shell hashes every pack entry at startup
and refuses to start on a mismatch. Data is served only by manifest entry ID, with bounded
range responses.

## Source delivery paths (measured `docs/evidence/phase0/source-probes.json`)

| Source | Range | Browser CORS | Path |
| --- | --- | --- | --- |
| Protomaps PMTiles (pmtiles.io) | yes | yes | direct webview range reads |
| Earth Search Sentinel-2 COGs (AWS) | yes | yes | native GDAL tiles (UTM COGs cannot be displayed directly in the browser) |
| Copernicus DEM GLO-30 (AWS) | yes | **no** | native range reads; hosted derivative for the web |
| Sentinel-2 L1C JP2 (GCP) | yes | **no** | native reads; pipeline COG derivative for the web |
| WorldPop R2025A | **no** (200 for a range request) | no | pipeline derivative only; never stream into the renderer |
| NOAA GHCN-Daily, PROJ CDN | yes | yes | direct, or snapshot into a data pack |

`rust/public-data::SourceBehaviour::delivery_path()` encodes this rule, with tests.

## Lifecycle (from the plan, made concrete)

1. **Plan:** the planner resolves transitive requirements (style, glyphs, graph, index, CRS
   grids, tool packs). It previews new bytes, reusable bytes, scratch headroom and disk
   available.
2. **Fetch:** blobs stream to `*.part` files with the expected digest, resume from verified
   ranges, and retry idempotently.
3. **Verify and register:** size, digest, ABI and signature are checked. Versions are linked
   atomically, and the old version stays usable until the new one verifies.
4. **Use offline:** the transport refuses network sources (proved in the shell). GDAL curl and
   PROJ networking are off.
5. **Update or remove:** shared blobs are retained while pinned. LRU eviction applies to
   unpinned cache entries only.
