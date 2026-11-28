# Native library licences and distribution decisions

The generated inventory is in [`native-inventory.json`](native-inventory.json), and the notice
file shown by the installer is [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md). Regenerate
both with `pixi run python scripts/licences.py` after any toolchain change.

## Desktop core bundle (dynamically linked DLLs next to the executable)

39 conda-forge packages. The table groups them by obligation:

| Obligation | Packages | Distribution decision |
| --- | --- | --- |
| Permissive (MIT, BSD, Apache-2.0, Zlib, curl, HPND, blessing, 0BSD, bzip2, IJG) | GDAL (MIT), PROJ (MIT), ICU, OpenSSL, libcurl, libtiff, libjpeg-turbo, libpng, zstd, lz4, xerces-c, libxml2, libjxl, libwebp, brotli, SQLite, … | ship binaries; reproduce notices |
| LGPL-2.1-only | **GEOS**, **libiconv** | ship as separate unmodified DLLs (users can replace them); include the licence and a source pointer; never link statically |
| MPL-1.1 (file-level copyleft) | **libspatialite**, **freexl** | ship unmodified binaries; include the licence and a source location. SpatiaLite is a trimming candidate (0002) |
| Microsoft redistributable | VC++ runtime (vc14_runtime, vcomp14) | app-local redistribution under the VS redistributable terms |

## Routing worker

Valhalla 3.9.3 (MIT, statically linked), Protobuf 7.35 (BSD-3-Clause), Abseil (Apache-2.0),
zlib and the VC++ runtime. No copyleft obligations.

## Optional tool packs

| Pack | Licence | Decision |
| --- | --- | --- |
| Arrow/Parquet GDAL plugin set | Apache-2.0 plus permissive dependencies | optional download |
| GRASS hydrology | **GPL-2.0-or-later** | separately distributed and signed pack; never linked into the app; source offer published with each pack version. **Distribution review required before release** (0005) |

## Web UI and shell

MapLibre GL JS (BSD-3-Clause), pmtiles (BSD-3-Clause), React (MIT), Tauri, wry and
webview2-com (Apache-2.0 OR MIT). The full list of Rust crates and JS packages is generated with
`cargo about` / `pnpm licenses list`.

## Fonts and data

Noto Sans (OFL-1.1) is embedded in exports. Data licences and attribution strings are in
`fixtures/manifest.json` and must appear in map attribution and exports. OSM and Overture are
ODbL (share-alike applies to derived databases distributed in packs). Copernicus data carries
attribution, WorldPop is CC BY 4.0, and NOAA and Natural Earth are public domain.

Search and routing products (decision 0021): the place-search index and the routing graph are derived
databases of OSM and carry ODbL-1.0 with the OSM attribution in the catalogue. The WorldPop
population rasters (Global2 R2025A) carry CC BY 4.0 with "WorldPop (www.worldpop.org),
University of Southampton". The desktop installer ships the routing worker (Valhalla 3.9.3, MIT)
in `routing/`.
