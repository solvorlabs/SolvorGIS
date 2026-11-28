# Plan: country region packs, a customizable catalogue and downloads from gis.solvor.co.in

Status: design plan, not yet implemented (2026-11-27). Scope: complete ("all-part") packs for the **Netherlands**, **Australia**
and **India**; how users choose and download them; compression; and the builder changes needed
before country-size builds.

---

## 1. What a region pack is today

A region pack is one signed, versioned data set (`catalog.json` signed with Ed25519, every file's
size and SHA-256 listed). `pack_region.py` wraps it in an installable `.sgispack` together with a
starter project. Installing it gives a fully offline region.

| Part | File(s) | Built from | Used for |
| --- | --- | --- | --- |
| Base | `catalog.json`, `glyphs/`, `sprites/`, `overview.pmtiles` | Natural Earth, Noto Sans | labels, icons, small-scale map |
| Map tiles | `osm-<region>.pmtiles` (z9–14) | OpenStreetMap | the street map |
| Feature layers | `features/osm-<region>.gpkg` (9 layers, R-tree) | OpenStreetMap | identify, tables, selection, analysis |
| Search | `search/search-<region>.sqlite` (FTS5 + R-tree) | OpenStreetMap | place and address search, reverse lookup |
| Routing | `routing/graph-<region>.tar` + `valhalla.json` | OpenStreetMap (Valhalla 3.9.3) | directions, drive-time areas, matrices (car, bike, walk) |
| Population | `population/worldpop_<year>_<field>.tif` | WorldPop R2025A, 100 m | population counts and maps |
| Imagery | `imagery.pmtiles` | one Sentinel-2 L2A scene | satellite basemap |
| Elevation | `elevation/dem.tif`, `hillshade.pmtiles` | Copernicus DEM GLO-30 | profiles, terrain tools, hillshade |

Countries limit imagery and elevation to an area of interest (`--aoi`). Map, features, search,
routing and population are country-wide.

### Measured so far

| Region | OSM extract | Data set | `.sgispack` | Build time |
| --- | --- | --- | --- | --- |
| Luxembourg City (9 × 9 km) | 40 MB (whole country) | 45 MB | 48 MB | ~10 min |
| Delft (example, built in) | 120 MB (province) | 113 MB core files | 125 MB | ~15 min |
| Netherlands (stopped during tiles) | 1.35 GB | — | — | feature layers: 60 min; tiles: >40 min, unfinished |

Netherlands feature counts: 11.6M buildings, 2.8M roads, 2.4M land-use areas, 351k water bodies,
244k POIs, 238k waterways, 33k railway lines, 11k places, 2.9k boundaries. The feature store came
to 5.7 GB.

## 2. Size estimates for the three countries

These use the ratio between the extract and the finished pack seen so far (7–10×). The Netherlands
build calibrates them once it completes.

| Country | OSM extract (Geofabrik, 26 Nov 2026) | All parts, uncompressed | Without buildings | All parts, compressed (§6) | Peak disk while building, today / after §3 |
| --- | --- | --- | --- | --- | --- |
| Netherlands | 1.35 GB | 9.5–13 GB | ~4–6 GB | ~4–6.5 GB | 40–55 GB / ~25–30 GB |
| Australia | 0.93 GB | 6.5–9 GB | ~3–5 GB | ~2.6–4.5 GB | 26–36 GB / ~16–20 GB |
| India | 1.64 GB | 11–16 GB | ~5–8 GB | ~4.5–8 GB | 45–65 GB / ~28–35 GB |
| **All three** | 3.9 GB | **27–38 GB** | **12–19 GB** | **11–19 GB** | — |

Inputs downloaded once and cached in `~/.solvor-build/downloads`:
- the three extracts (3.9 GB);
- Sentinel-2 areas of interest (read with range requests, small);
- DEM tiles (tens of MB per area of interest);
- WorldPop for NLD, AUS and IND: total plus 12 age/sex files per year, about **1–6 GB**, most of it India.

## 3. Builder changes needed before country builds

Ordered by necessity. Items 3.1–3.4 are **required** for Australia and India; the rest make
builds much faster and smaller.

1. **Population in blocks (required).** `worldpop()` reads the whole country box into one float64
   array, and keeps every field in memory for the derived age groups.
   - Australia's box is about 49,000 × 41,000 cells at 3 arc-seconds, roughly 16 GB per field; India
     is about 10 GB per field. That doesn't fit in 32 GB.
   - Change: process in blocks of 4,096 × 4,096 cells, with sums and the "minus" fields computed per
     block, writing tiled, deflate-compressed output.
   - Memory: under 1 GB whatever the country.
2. **Duplicate check without a set of every ID (required at this scale).** `build_feature_store`
   keeps every kept feature ID in a Python set. For India and Australia that is tens of millions of
   integers (several GB).
   - The only real overlap is a closed way kept as a line *and* as an area. Remember only the way IDs
     kept as lines, in a compact sorted array (or a bitmap such as roaring), and check areas against
     it.
   - Expected memory: 100–300 MB.
3. **Safe shared downloads (required for parallel builds).** Write to `*.part` with a per-file lock,
   then rename, so two builds never fetch or read the same cache file at once (Natural Earth, fonts,
   WorldPop files shared by several regions).
4. **Move, don't copy, the finished data set (required for the disk budget).** Today the staging
   folder is copied into `.build/datasets/<id>/<version>`, so a complete second copy exists for a
   while. Move it instead. Also delete the two OSM cuts and the tile-building database as soon as
   each step finishes. This lowers peak disk by about 40 %.
5. **Fast vector tiles.** The GDAL PMTiles writer is single-threaded and slow at country scale: over
   40 minutes for the Netherlands, unfinished. Options:
   - **Planetiler** (Java, multi-threaded): builds a country in minutes. It needs a Solvor profile
     with the same 9 layers, attributes and zoom ranges, and tile feature IDs equal to the
     feature-store IDs (`node×10+1`, `way×10+2`, `relation×10+3`). Planetiler lets a profile set
     feature IDs, so this is supported. **Recommended.**
   - Keep GDAL, but run one tile build per zoom range or per area in parallel and merge PMTiles
     archives. Simpler, about 4–8× faster on 16 cores.
   - Tippecanoe has no native Windows build; it works only under WSL or Linux.
6. **Feature layers in parallel.** Split the extract by tag with `osmium tags-filter` (fast,
   multi-threaded) into one small file per layer (buildings, roads, water…), then build the nine
   layers at once and merge them into one GeoPackage. Expect 3–5× faster.
7. **Routing on all cores.** The graph build uses `--mjolnir-concurrency 4`; use every core. On
   Windows, build inside a Docker volume instead of a bind-mounted folder (bind mounts are slow
   under Docker Desktop). On Linux this matters less.
8. **Parts as separate files (for customizable packs, §5).**
   - Write buildings as their own tile set (`osm-<region>-buildings.pmtiles`) and their own
     GeoPackage, separate from the other layers.
   - Write population per year.
   - Catalogue entries name the part they belong to.
9. **Compression at packaging time (§6).**
10. **Later, for larger countries** (not needed for these three):
    - regions that cross the 180° line, such as the US with Alaska;
    - splitting a country into several packs;
    - a builder that streams the whole pipeline.

**Expected build times on a 16-core machine with 32 GB RAM and NVMe storage:**

| Country | Builder today | After 3.1–3.7 |
| --- | --- | --- |
| Australia | ~3.5 h | ~35–50 min |
| Netherlands | ~5 h | ~50–70 min |
| India | ~6 h | ~60–90 min |

## 4. Build schedules

### 4.1 One after another

| Order | Windows workstation (150 GB free) | Linux server (100 GB free, Ubuntu) |
| --- | --- | --- |
| Australia → Netherlands → India | Builder today: ~14–15 h. After §3: ~2.5–3.5 h. Peak disk = the largest single build (India). | Same order. Builder today: ~15–18 h (server cores and disks are often slower; routing is faster on Linux). After §3: ~3–4 h. Clean work files after each build. |

### 4.2 In parallel

Each country uses its own pin file, work folder, routing folder and output folder, so builds
don't touch each other's files. Most steps use one core, so three builds use the 16 cores well.

| Machine | Builder today | After §3 |
| --- | --- | --- |
| Workstation | **Not advisable for all three.** Peaks add up to 110–155 GB against 150 GB free, and the population step for Australia and India runs out of memory. Australia and the Netherlands together is possible. | **All three at once.** Peaks ~70–85 GB, memory ~10–15 GB in total. Done in about the time of the longest (India), ~1.5 h. |
| Server | **No** (disk). | **Yes, but tight:** ~70–85 GB peak against 100 GB. Run Australia and the Netherlands together, then India; or all three with the work folder on a second disk. |

Command shape (after §3), one process per country:

```bash
pixi run python pipelines/public-data/build_dataset.py --pin pipelines/public-data/regions/solvor-netherlands.pin.json &
pixi run python pipelines/public-data/build_dataset.py --pin pipelines/public-data/regions/solvor-australia.pin.json &
pixi run python pipelines/public-data/build_dataset.py --pin pipelines/public-data/regions/solvor-india.pin.json &
wait
for r in netherlands australia india; do pixi run python pipelines/public-data/pack_region.py --id solvor-$r --parts; done
```

The pins for Australia and India are written by:

```bash
pixi run python pipelines/public-data/make_region.py --name Australia --id solvor-australia --extract australia --countries AUS --bbox 112.9,-43.7,153.7,-10.6 --aoi 150.9,-34.0,151.35,-33.7
pixi run python pipelines/public-data/make_region.py --name India --id solvor-india --extract india --countries IND --bbox 68.1,6.7,97.4,35.7 --aoi 77.0,28.4,77.4,28.9
```

The areas of interest are Sydney and Delhi; the Netherlands uses Utrecht.

### 4.3 Building on a Linux server (Ubuntu 24.04)

The builder has run only on Windows so far. Its tools (GDAL, osmium, PROJ, Rust, Docker for
Valhalla) are all available on Ubuntu through the same pixi environment, so it should work, but:
1. Do a short first run with Luxembourg City.
2. Install Docker Engine (`apt install docker.io`) and add your user to the `docker` group.
3. Expect the first build to also compile `solvor-location-index` (Rust) for Linux.

## 5. Customizable packs: choose the layers and features

### 5.1 Parts

A region is offered as **parts** that can be installed separately, and added to later:

| Part | Depends on | Typical share of a country pack |
| --- | --- | --- |
| **Base** (catalogue, fonts, icons, overview, starter project) | — | < 1 % (always installed) |
| **Map** (roads, water, land use, places, boundaries, railways, waterways, POIs: tiles and features) | Base | 25–35 % |
| **Buildings** (tiles and features) | Base | 35–50 % |
| **Search** (places, addresses, streets) | Base | 10–15 % |
| **Routing** (car, bike, walk) | Base | 8–12 % |
| **Population** (per year: total; age and sex where available) | Base | 1–10 % |
| **Imagery** (area of interest) | Base | 1–3 % |
| **Elevation and hillshade** (area of interest) | Base | 1–3 % |

Feature *layers* inside the Map part are a finer option, for example roads only. It's the same
mechanism with one entry per layer; it is offered in the catalogue only when that saves real space.

### 5.2 How it fits the signed format

- The region's `catalog.json` stays **one signed document** listing every file, each tagged with its
  `part`. Partial installs therefore keep the full chain of trust.
- `DataSet::open` verifies only the files of installed parts. A layer whose part isn't installed
  shows "Not installed. Add the Buildings part (2.1 GB)" instead of failing. Tools that need a
  missing part (directions without Routing) say which part to add.
- Each part is published as its own compressed file plus a small JSON manifest (§7.1). Adding a
  part later downloads only that part; shared files are never downloaded twice (content-addressed,
  as packages already are).

### 5.3 What the user sees (desktop: Offline → Download a region)

1. A list and a map of regions from the catalogue: name, data date, total size.
2. Choose a region; tick parts (Map and Base are ticked by default). The size updates as you tick:
   *"Netherlands: Map, Search, Routing = 3.2 GB download, 7.9 GB on disk."*
3. Download with progress, Pause and Resume. It continues after a restart, reuses files already
   present and checks each file before installing.
4. The region opens as a project. **Add parts** and **Check for a newer version** are always
   available. Updating downloads only the parts that changed.

## 6. Compressing packs

### 6.1 Measured (xz preset 6 and deflate 6, per file)

| File type | Luxembourg City | Delft | Why |
| --- | --- | --- | --- |
| Feature layers (GeoPackage) | 3.7× | 3.8× | text-like attributes, sparse pages |
| Search index (SQLite FTS5) | 6.0× | 9.6× | text and repeated tokens |
| Routing graph (Valhalla tar) | 3.8× | 4.0× | structured binary |
| Map tiles, imagery, hillshade (PMTiles) | 1.0× | 1.0× | each tile already gzip- or WebP-compressed |
| Elevation and population (GeoTIFF) | 1.0× | 1.0× | already deflate-compressed |
| **Whole pack** | **2.9×** | **3.7×** (deflate: 2.6×) | |

Country packs carry a larger share of map tiles (incompressible), so expect **about 2–2.5×**
overall. The Netherlands would shrink from ~10–13 GB to ~4–6.5 GB.

### 6.2 Proposal

- Compress each part file with **zstd** (level 19, long window). Its ratio is close to xz, it
  decompresses several times faster and streams. Store tiles and rasters uncompressed inside the
  part, since compressing them again gains nothing.
- The manifest records each file's size and SHA-256 *after* decompression, and the compressed size
  for download progress. Install streams: download, decompress, hash, write; no second copy on disk.
- The current single-file `.sgispack` gains a compressed variant. The container format already
  stores a manifest and entries, so a version-2 entry gains a `codec` field; older `.sgispack`
  files stay readable.
- Keep map tiles as they are: PMTiles with gzip tiles, which browsers and MapLibre read directly.
  Re-encoding tiles with zstd would break the hosted viewer.
- **Effect on hosting:** all three countries with every part, compressed, are about **11–19 GB**.
  That fits comfortably on a small server, or on most file-hosting plans.

## 7. Distribution from gis.solvor.co.in

### 7.1 Files on the download server (static files over HTTPS, with range requests for resume)

```
downloads/
  index.json                     signed list of regions (name, bbox, version, parts, sizes, links)
  desktop/0.1.0/                 installers, update signature, latest.json
  tool-packs/                    *.sgistool
  packs/netherlands/<version>/
    catalog.json                 the signed data set catalogue (every file, tagged with its part)
    parts/base.zst  map.zst  buildings.zst  search.zst  routing.zst  population-2025.zst  imagery.zst  elevation.zst
    parts/*.json                 per-part manifest: files, sizes, digests, codec
    netherlands-<version>.sgispack   everything in one file, for manual download (compressed)
  packs/australia/…   packs/india/…
  SHA256SUMS.txt
```

### 7.2 Three ways for a user to get a region

1. **In the app (recommended):** **Offline → Download a region**. The catalogue is read from
   `https://gis.solvor.co.in/downloads/index.json`; choose parts, then download (§5.3).
2. **From the website:** **gis.solvor.co.in/download/#regions** lists every region and part with its
   size, date and checksum.
   - Download the complete `.sgispack`, or single parts.
   - In the app: **Offline → Package file → Import**.
   - This works for computers that are never online: download elsewhere, carry it on a USB stick.
3. **Install from link:** paste the region link (`https://gis.solvor.co.in/downloads/packs/netherlands/`)
   into **Offline → Install from link**. The app reads the manifests and offers the same part
   choices as the catalogue.

The website's "Region packs" guide shows all three, with screenshots, and the download page links
the region files.

### 7.3 Signing and trust

- `index.json` and each region's `catalog.json` are Ed25519-signed with the data set key; the app
  holds the public key.
- A file that doesn't match its digest is rejected and downloaded again.
- Nothing installs from a link without the signature check.
- Mirrors (Google Drive, object storage) can be listed as alternative URLs per part. The signature
  makes the host irrelevant to trust.

## 8. Work plan

| # | Work | Result | Estimate |
| --- | --- | --- | --- |
| 1 | §3.1–3.4: population in blocks, compact duplicate check, safe shared downloads, move instead of copy | AU and IN buildable; parallel builds safe | 1 day |
| 2 | §3.5 (Planetiler profile, or parallel GDAL tiles) and §3.6–3.7 | Country builds in about an hour | 1–2 days |
| 3 | §3.8 parts: tagged catalogue, buildings separate, per-year population | Customizable packs | 1 day |
| 4 | §6 zstd parts and compressed `.sgispack` (container v2) | 2–2.5× smaller downloads | 0.5–1 day |
| 5 | §5.2 partial installs in the app; "Not installed" layers; Add parts | Customizable installs | 1 day |
| 6 | §5.3 and §7 catalogue (`index.json`), Offline → Download a region, Install from link with parts | In-app catalogue | 1–2 days |
| 7 | Build NL, AU and IN in parallel (§4.2); upload to the download server; publish `index.json` | Three countries online | ~2 h of building + upload |
| 8 | Tests: partial install offline, add a part later, resume after interruption, tampered part rejected, update to a new version downloads only changed parts; country budgets (route 100 km, first use) | Evidence for the release record | 0.5 day |

**Acceptance checks**
- A user offline installs Netherlands Map + Routing from a USB stick, routes Amsterdam → Eindhoven,
  and sees Buildings as "Not installed".
- Later, online, they add Buildings and only that part downloads.
- An interrupted download resumes.
- A changed byte in any part is rejected.
- The catalogue shows correct sizes.
- Install time and disk match the manifest.
