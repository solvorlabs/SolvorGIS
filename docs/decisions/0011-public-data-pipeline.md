# 0011 — Minimal public data pipeline and immutable data sets

**Status:** Accepted (Windows measured) · 2026-11-19

## Decision

`pipelines/public-data/build_dataset.py` turns pinned upstream inputs
(`dataset.pin.json`) into **one immutable, versioned, signed directory**
`.build/datasets/<id>/<version>/`. Phase 1 builds one region, `solvor-delft`
(version `2026.11.19-5c051529`, 23 files, 51.8 MiB; see
`.build/evidence/core/dataset-build.json`, written by `pixi run dataset`).

| Output | Built from | How |
| --- | --- | --- |
| `osm-delft.pmtiles` (MVT) | Geofabrik Zuid-Holland extract, sha256-pinned | GDAL OSM → GPKG with `preserveFID`, then the GDAL MVT/PMTiles writer |
| `features/osm-delft.gpkg` | same | Same FIDs as the tiles, with an R-tree index. Used for exact queries |
| `overview.pmtiles` | Natural Earth 1:50m | z0–7 simplified overview |
| `imagery.pmtiles` | one Sentinel-2 L2A scene (STAC item pinned) | GDAL MBTiles (WebP, with overviews), then `pmtiles.convert` |
| `hillshade.pmtiles`, `elevation/dem.tif` | Copernicus GLO-30 tiles | Mosaic and clip. COG for samples; hillshade through MBTiles → PMTiles |
| `glyphs/`, `sprites/` | protomaps basemaps-assets at a pinned commit (Noto Sans, OFL), plus self-drawn sprites | copied or rendered |
| `catalog.json` | — | Datasets, sources, basemaps, attribution, file digests. Signed with Ed25519 |

* **Stable feature IDs.** The ID encodes the OSM type (`node*10+1`, `way*10+2`,
  `relation*10+3`). It is the same in the vector tiles (MVT feature id), the GeoPackage FID,
  the popup, the selection and the hosted API. That lets render hit-testing hand off to the
  exact query without a lookup table.
* **Immutability.** The version is `<build date>-<hash of every output file's path and digest>`. The `current`
  file only points at a version. The hosted `/data/{id}/{version}/…` route serves only files
  listed in the signed catalogue, with `immutable` caching and HTTP Range support. The
  desktop serves the same bytes from disk at `http://solvor.localhost/data/…`.
* **Attribution.** Every source in the catalogue has an attribution label. The canvas shows
  the labels for the visible sources, and the public viewer footer repeats them.
* **Signature.** The catalogue is verified against
  `pipelines/public-data/dataset-signing-key.pub`, which `gis-engine` embeds. The private key
  stays outside the repository (`~/.solvor-build/keys`).

## Why

The PMTiles driver in GDAL 3.12 writes vector tiles only, so raster layers go through
MBTiles. GDAL builds the overviews correctly, and the pmtiles library converts losslessly.
One small region keeps the build quick and the data set small (52 MiB), and it still covers
every source type the later phases need.

## Revisit when

* country-scale regions are needed (Phase 2 downloads): move vector tiling to a streaming
  tiler and measure the build;
* the hosted data path moves to object storage + CDN (the route contract stays the same).
