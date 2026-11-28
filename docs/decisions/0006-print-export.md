# 0006 — Print scene and Cairo renderer

**Status:** Accepted (Windows measured) · 2026-11-19

## Decision

- A **serializable print scene** (`rust/print-export::Scene`: page in mm, map frame, extent
  CRS, raster layers, vector paths, labels, title, attribution, north arrow) is the single
  input to every exporter. The viewer preview will render the same scene in Phase 7.
- **Vector output.** Cairo 1.18.6 (`cairo-rs` 0.22, glib-free) renders PDF and SVG, with text
  from a **pinned font file loaded through FreeType** (Noto Sans here). PDFs embed font
  subsets. SVG text becomes glyph outlines.
- **Raster output** is rendered in **256-row bands** into an RGB24 Cairo surface:
  - **PNG** streams through `png::StreamWriter`, with pHYs DPI set.
  - **JPEG** streams through mozjpeg scanlines in **baseline** mode. The default profile
    (progressive scans, optimized coding, trellis) buffers whole-image coefficients and
    defeated banding: 147 MiB peak at A3 300 dpi before the fix, 24 MiB after.

## Evidence (measured by `pixi run bench`; `.build/evidence/proofs/print-proof.json`)

The outputs were checked with independent readers: pypdf, `xml.etree`, and GDAL's PNG/JPEG
drivers.

- **PDF:** A3 media box (1190.55 × 841.89 pt), embedded `NotoSans` subset, more than 1,000
  path operators, frame clip, embedded raster, extractable title including "—". 1.15 MB.
- **SVG:** size in mm, paths, clipPath, embedded image, glyph outlines. 5.7 MB.
- **PNG and JPEG at A3/300 dpi** (4961×3508): background white outside the frame, raster
  inside it, clipped at the frame.
- **Memory (peak working set per process):**

  | Output | Peak | Full-frame buffer it avoids |
  | --- | --- | --- |
  | PDF + SVG | 40 MiB | — |
  | A3 PNG | 24 MiB | 66 MiB |
  | A3 JPEG | 24 MiB | 66 MiB |
  | 15940×11272 PNG (180 MP, 15.6 s) | 45 MiB | 685 MiB |

## Open items

- Text shaping currently uses Cairo's simple glyph path. HarfBuzz shaping for complex
  scripts is a Phase 7 task. The pinned FreeType face already fixes the font stack.
- Georeferenced TIFF export goes through GDAL (Phase 7).
