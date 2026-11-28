# 0022 — Comparison, cartography, charts and print

**Status:** Accepted (Windows measured) · 2026-11-22

## Decision

1. **Project schema v4.** Cartography is part of the saved document, so the map, the legend,
   the print scene and every export read the same values. v4 adds:
   - `LayerStyle.renderer`: single, categorized, graduated, choropleth, heatmap or rules, with
     stored breaks, colours and categories, plus a `summary` that records whether classes came
     from all values or a sample;
   - `LayerStyle.label`: a text template, a zoom range, size, colours, placement and overlap;
   - `comparison` (split view), `layouts` (print), `charts` and `dashboards`.

   Rule conditions are typed objects (`{field, op, value}` with `eq`, `ne`, `lt`, `le`, `gt`,
   `ge`, `in`, `isNull`, `notNull`), not expression strings, so they compile the same way to
   MapLibre expressions, the Rust print scene and SQL-free host filters. v3 documents roll
   forward unchanged (`v3_to_v4` only bumps the version); the v3 schema stays as history.
2. **One set of styling rules in two languages.** `cartography.ts` (map) and
   `workspace-data/src/cartography/style.rs` (print) implement the same rules:
   - k classes have k − 1 interior breaks; a value equal to a break belongs to the upper class
     (MapLibre `step`);
   - missing values use `nullColor`; categories are compared as strings; `showOther: false`
     hides other values; with rules, the first match wins, then `elseColor` or nothing;
   - a label whose field is missing is left out (`{{` and `}}` escape braces).

   `tests/cartography/cases.json` holds shared cases that both test suites evaluate: the TS
   suite runs the compiled MapLibre expressions through the style-spec evaluator. Legends come
   from the same function (`legendEntries` / `legend_entries`), so the map, the layer
   inspector, the Share panel, the public viewer, the legend SVG and printed legends match.
3. **Bounded summaries.** Classes come from a host summary: up to 500,000 rows are scanned and
   the classification uses all numeric values, or an evenly spaced sample of 5,000. The style
   editor says which one it used (stored in `renderer.summary`). Quantile is type 7; natural
   breaks (Jenks) run on at most 2,000 sorted samples. A choropleth with `normalizeBy` is
   summarized on the ratio; a zero or missing denominator counts as no data.
4. **Split view.** The left pane is the workspace map (tools, identify, selection). The right
   pane is a display map with its own basemap and layer list. Linking works like this:
   - each pane's move schedules one `jumpTo` of the other per animation frame;
   - that `jumpTo` carries an origin tag, and moves with the tag are not sent back;
   - a move that leaves a pane's camera where both were last put (a resize, a restyle) is not
     sent on either.

   The gate counts the events: one move gives one follow and no echo. A pane becomes active
   when a gesture on it ends, or when it gets keyboard focus without a pointer. It is never
   activated at pointer down, because a document change at the start of a drag cancels the
   pan. On screens under 768 px, `auto` stacks the panes.
5. **Charts filter the map through an explicit filter.** Charts read host aggregates: bar
   (top categories plus "other"), line (ordered keys) and histogram (equal bins; the last bin
   includes its upper bound). Each row carries the typed conditions that select its features.
   - **Click.** Clicking a bar sets a transient `crossFilter` (never saved): the layer, those
     conditions and the chart that set it.
   - **Map.** The map ANDs the filter into the layer's style filters. A chip shows it, with a
     reset.
   - **Charts.** The chart that set the filter keeps showing every bar. Other charts of the
     same layer show filtered numbers. Map movement never changes a filter, so there is no
     feedback loop.
   - **Dashboard.** It saves the widget order and a separate order for narrow screens. Every
     chart has a data table with a filter button per row.
6. **Print scene.** `build_scene` turns a saved (or unsaved, sent by the editor) document and a
   layout into a resolved `MapScene`:
   - **Geometry.** Web Mercator, with page units in mm.
   - **Basemap.** Vector shapes for the street basemap; images for imagery and hillshade.
   - **Layers.** Styled shapes for vector layers, heatmap rasters, user rasters, and labels.
   - **Page elements.** Elements are anchored to a page corner, so they keep their offsets
     when the page size changes.
   - **Labels.** Placement is greedy and deterministic: by priority, then input order, with
     box collision and an inside-frame test. Text uses an embedded Noto Sans with unhinted
     metrics, so a 60 dpi preview places exactly the labels a 300 dpi export does.
   - **Digest.** The scene digest covers geometry, styles, text and image bytes. It is
     written into the PDF Subject, a PNG tEXt chunk and the GeoTIFF metadata. The preview is
     rendered from the same scene.
7. **Export runner.** It renders to `.<name>.part-<ulid>`, reads the file back, validates
   it, then renames it:
   - **PDF.** The MediaBox is read back, inflating the object streams.
   - **SVG.** The root width and height, with their unit, must equal the page.
   - **Rasters.** GDAL checks the size, and the EPSG code and transform for a GeoTIFF.

   By format:
   - **PDF and SVG** keep vector paths.
   - **PNG** is RGBA. Alpha is kept when the export is transparent.
   - **JPEG** is composited on the page colour.
   - **GeoTIFF** is the frame only: EPSG:3857, RGBA, tiled DEFLATE. It is refused for a
     rotated frame.

   Limits: 10–1200 dpi, 20,000 px per side, 250 megapixels. Each axis maps onto whole pixels,
   so edges are fully covered and a GeoTIFF's transform matches its pixels exactly. The
   desktop writes to the export folder; the hosted API returns a download with the digest in
   `X-Solvor-Export`.
8. **Handoffs.** Share shows the legend and the attribution of the visible layers, and
   downloads:
   - a style document (`solvor-style` v1: layers, styles, legend, attribution);
   - a legend SVG.

   Published maps show the same legend. The desktop native bundle now includes `cairo.dll`
   and `freetype.dll` with their closure (`native_bundle.py` roots).

## Consequences

- One renderer (Cairo) writes every format on both hosts. Independent readers check the
  output: PDF.js, pypdf and the browser's SVG engine, with GDAL for the rasters.
- Service layers (WMS/XYZ) are not printed yet. The scene lists them as skipped, and the
  preview shows a warning.
- The final navigation test still needs human participants. It is planned in
  [docs/release/navigation-test.md](../release/navigation-test.md) and is not claimed.
