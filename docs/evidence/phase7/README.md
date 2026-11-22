# Phase 7 evidence — comparison, cartography, charts and print (Windows 11 x64)

Phase 7 covers **MAP-04–06 and OUT-01–03**. Every result below comes from a repeatable
command, and its output is recorded next to this file. Run date: 2026-11-22, on the reference
machine from [0009](../../decisions/0009-platform-matrix-and-budgets.md). Decision:
[0022](../../decisions/0022-comparison-cartography-charts-print.md).

| Command | Writes |
| --- | --- |
| `pixi run test` | console. Includes the `cartography` suite and the TS cartography and handoff tests |
| `pixi run exit-gate-phase7` | [exit-gate.json](exit-gate.json). The exports, the facts and the Playwright reports go to `tests/proof-output/phase7/` |

## Build items

| # | Plan item | Where | Verified by | Result |
| --- | --- | --- | --- | --- |
| 1 | Split view: independent panes, link toggle (centre, scale, bearing), origin tag, one update per animation frame, restore from the project, obvious active pane, responsive | `components/Compare.tsx` (`linkMaps`, `MapSplit`, `ComparePanel`), `doc.comparison` | Gate, both hosts: one left move gives exactly one tagged follow and no follow back (resizes and restyles are not sent on); a real drag in the right pane moves the left one; unlinked panes keep their own view; linked state, right view and active pane are restored on reopen; panes stack at 600 px (web) | **Pass** |
| 2 | Style editors: single, categorized, graduated, choropleth, heatmap, typed rules; bounded summaries with sampling disclosed; labels (template, scale range, placement); legends from the same classes; overlap, sparse and missing tests | `components/Symbology.tsx`, `cartography.ts`, `cartography/style.rs`, `/cartography/summary` | Shared cases in `tests/cartography/cases.json`, run by both the TS suite (compiled MapLibre expressions) and the Rust suite; summary limits; ratio summary; label placement never overlaps and stays in the frame; gate: categorized buildings by *class* with “Other” and “No data”, and labels saved | **Pass** |
| 3 | Bar, line and histogram charts over aggregates; explicit cross-filter; no feedback loop; active-filter chip with reset; saved dashboard with narrow-screen order; accessible data view | `components/Dashboard.tsx`, `/cartography/aggregate`, `crossFilter` in the style compiler | Gate: clicking *house* filters the map (every rendered building — 563 in the test view — is a house); the source chart keeps every bar; a second chart's total equals an independent aggregate with the same filter (42,997); the table has a row per bar; reset clears the chip, the filter and the totals | **Pass** |
| 4 | Print layout: A4, A3 and custom pages; extent and scale; labels, annotation, legend, north arrow, scale bar, attribution; physical units; predictable page-size changes; preview from the same versioned scene | `components/Print.tsx`, `cartography/print.rs`, `print-export/src/map.rs`, `/layouts/{id}/preview` | Gate: A4 → A3 keeps every element's corner offsets; preview digest = export digest (`f082a259…`); the labels placed by the preview equal those of every export (Rust test, unhinted font metrics) | **Pass** |
| 5 | Export runner: PDF/SVG vector, PNG/JPEG at a DPI within limits, georeferenced GeoTIFF of the frame, staged write → validate → commit, JPEG background, alpha | `cartography/mod.rs` (`export_scene`, `validate`), `/layouts/{id}/export`, `layout_export` | See the exit gate below; the Rust test covers opaque and transparent alpha, refusal of a rotated GeoTIFF, and no overwrite of an earlier export | **Pass** |
| 6 | Publish and download handoffs for styles, legends and attribution; help and example project | `handoff.ts`, Share panel, public viewer legend, `components/Help.tsx`, `exampleProject` | `handoff.test.ts`; gate: Share shows the attribution, *Download style* gives a `solvor-style` document with the layer styles, *Download legend* gives an SVG with the sources | **Pass** |

## Exit gate

The independent readers are not Cairo:
- PDF.js 6.4.299 and pypdf 7.1.1 for PDF;
- the Edge SVG engine and Python ElementTree for SVG;
- GDAL 3.12.3 for the rasters.

The gate computes the expected GeoTIFF extent itself from the layout's centre, scale and
margins.

| Gate condition | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Linked imagery comparison | ✅ The two Sentinel-2 dates over Florence (13 June, 19 September 2025), one per pane, linked. Hosted and desktop (offline) | ⏳ | ⏳ |
| A chart filters the map | ✅ *Buildings by type* → *house*. The map shows only houses. The chip resets. No feedback into the source chart | ⏳ | ⏳ |
| Compose an attributed map and export every format from a clean desktop install without network access | ✅ The signed NSIS installer is installed per user into an empty folder. PATH holds only the Windows system folders, and networking is blocked (no external request). The A3 layout has a title, legend, north arrow, scale bar and attribution (“© OpenStreetMap contributors”). PDF, SVG, PNG, JPEG and GeoTIFF exported. The app uninstalls cleanly | ⏳ | ⏳ |
| SVG and PDF in independent readers | ✅ **PDF**: 1 page, 1190.55 × 841.89 pt = A3 landscape. PDF.js renders it and finds the title and the attribution in the text, with 48,868 vector path operators and no images. **SVG**: 420 × 297 mm, parsed and rendered by Edge, 27,000+ paths | ⏳ | ⏳ |
| Raster extent, projection, DPI or dimensions | ✅ **PNG**: 2480 × 1754 at 150 dpi, RGBA, fully opaque. **JPEG**: same size, 150 dpi, white page. **GeoTIFF**: the frame only, 2362 × 1530, EPSG:3857, origin equal to the oracle (0.0 m error), pixel size within 0.03 % (whole-pixel rounding), RGBA, scene digest in its metadata | ⏳ | ⏳ |
| Hosted output on matching inputs | ✅ Same scene digest on web and desktop. Byte-identical PDF. Pixel-identical GeoTIFF and PNG | ⏳ | ⏳ |
| Final navigation tasks | ⏳ **Pending.** The test needs five human participants; see [navigation-test.md](navigation-test.md). The automated specs complete every task through the visible controls, which shows the tasks can be done but not that people find them | ⏳ | ⏳ |

**The automated Phase 7 gate passes on Windows.** The human navigation test is still open, as
it is for Phase 1. Linux and macOS desktop builds remain open, as in earlier phases. In CI, the
`phase7` job runs this gate.

## Requirement coverage

| ID | Test in the plan | Evidence |
| --- | --- | --- |
| MAP-04 | Compare two layers or dates side by side, linked and unlinked, restored with the project | Gate comparison checks (both hosts) |
| MAP-05 | Style by category, class, rate and density; rules; labels by scale; legend from the same classes; sampling disclosed | Shared cases (TS + Rust), summary tests, gate style step |
| MAP-06 | Charts linked to the map with a visible, resettable filter and an accessible data view; saved dashboard | Gate chart step; `Dashboard.tsx` narrow order |
| OUT-01 | Print layout with page sizes, scale, elements and physical units | Gate print step; layout element offsets kept on A3 |
| OUT-02 | Export PDF/SVG/PNG/JPEG/GeoTIFF with validated dimensions, DPI, projection | Gate file checks and independent readers; Rust export tests |
| OUT-03 | Publish and download styles, legends and attribution | Share handoffs, public viewer legend, `handoff.test.ts` |

## Notes and findings

1. **The SVG page was 2.83× too large.** Cairo's `set_document_unit(Mm)` relabels the numbers
   without converting them. The surface is sized in points, so the root element said
   `width="1190.55mm"` for an A3 page. The Phase 0 proof renderer had the same bug. Both now
   write points, and the export check reads the size back with its unit.
2. **Activating a pane cancelled the first drag.** The pane was marked active at pointer down,
   and the document change cancelled MapLibre's pan. It is now marked active when the gesture
   ends.
3. **Resizes leaked through the link.** The top bar reflowed when the save label changed.
   That resized the panes, and the resulting untagged moves were sent to the other pane. The
   linker now ignores moves that leave a pane's camera unchanged, and the save label has a
   fixed width.
4. **A CSS class collision.** The orientation class `side` matched the panel class `.side`
   (z-index 3), which hid the map tools in split view. The orientation classes are now
   `orient-*`.
5. **Preview and export placed different labels** (56 against 55) because of hinted font
   metrics. Metrics are now unhinted, and a test requires equal label reports across
   resolutions.
6. **Partial edge pixels.** 297 mm at 150 dpi is 1753.94 px, so the last row was 94 %
   transparent. Each axis now maps onto whole pixels, so opaque exports are fully opaque and
   the GeoTIFF transform describes its pixels exactly.
7. **Exports no longer overwrite earlier files** in the desktop export folder. Repeated names
   get `-2`, `-3`, and so on. The gate found this because its extra API export replaced the
   UI's PNG.
