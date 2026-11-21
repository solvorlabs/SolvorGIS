# 0020 — Terrain, water and 3D

**Status:** Accepted (Phase 5) · 2026-11-21. Supersedes the runtime part of
[0005](0005-hydrology.md) for in-app hydrology.

## Decision

### Elevation sources

A **registry** (`terrain.rs`) lists every DEM a project can use:
- the public data set's elevation entries;
- the project's single-band rasters.

Each entry gives:
- the native grid spacing in metres, and as the provider writes it;
- the vertical units and vertical datum (`null` when not recorded, never guessed);
- the CRS, bounds, size and documentation (description, licence, attribution).

Analysis always reads the **native grid**. The map's 3D terrain uses **Terrain-RGB tiles**
(Mapbox encoding, 0.1 m steps). They are rendered on request from the same file, bilinear, by
the hosted API (`/elevation/terrain/…`) and by the desktop protocol (`terrain/…`). NoData
encodes 0 m in tiles only; analysis keeps it as NoData.

**Profiles** sample a line every `intervalM` metres along the WGS 84 ellipsoid (Karney), plus
the end point. The interpolation is explicit: bilinear between cell centres, or the containing
cell. A sample without data is a **gap**: it is null in the result, breaks the chart line, and
is excluded from minimum, maximum, gain and loss.

**Contours** use GDAL's contour generator on the native grid, so no resampling changes the
levels. Lines run to the outer edge of the grid (pixel-is-area). Each line carries:
- its elevation in the DEM's units, and in metres when the units are known;
- its length in metres, measured in the DEM's metric CRS or the working UTM/LAEA CRS.

Stats give lines and length per level and the elevation range.

### Surface tools

Slope, aspect and hillshade use **Horn's 3 × 3 gradient** on a metric grid.
- A DEM in a geographic CRS is resampled onto the UTM grid of its centre at its native spacing.
  The method comes from `options.resampling`, asked when unset.
- Vertical units come from the band unit or the data set catalog, which is pinned in the spec at
  submission. When neither records them, the run asks for `options.verticalUnits` (metres, feet,
  US survey feet).
- Each strip is read with a **one-row halo**, so values on both sides of a strip boundary equal
  an unsplit computation. A test checks rows 255/256 of a 600-row plane.

| Output | Rule |
| --- | --- |
| Slope | `atan(|∇z|)` in degrees, or `100·|∇z|` percent |
| Aspect | compass direction of steepest descent, 0–360° clockwise from north; **flat = −1** |
| Hillshade | `255 · max(0, n · L)`; sun azimuth (from north) and altitude; `zFactor` exaggeration |
| Edges and NoData | a cell on the grid edge, or with any NoData neighbour, is NoData |

Results agree with GDAL's `gdaldem` on the same grid: hillshade within one grey level, slope
within 0.001°.

### Hydrology

Implemented natively (`analysis/terrain/hydro.rs`), replacing the GRASS tool pack for in-app
tools. Decision 0005 left that pack conditional on trimming it and a GPL distribution review.
The Phase 0 GRASS results are kept as the oracle.

1. **Conditioning:** Priority-Flood+ε (Barnes, Lehman and Mulla 2014). Edge and
   NoData-adjacent cells seed the flood. Depressions are raised to their spill level plus the
   smallest representable step, so every cell has a downslope path. Filled cells and the
   maximum fill depth are reported.
2. **Directions:** D8 steepest descent, with diagonals √2 cell lengths away. Codes are
   1 = E, 2 = SE, 4 = S, 8 = SW, 16 = W, 32 = NW, 64 = N, 128 = NE, and 0 for draining off the
   region. Ties go to the first code in that order.
3. **Edge assumption** (the same as GRASS `r.watershed`): edge and NoData-adjacent cells drain
   out of the region. An edge cell whose natural descent would enter the grid marks everything
   downstream as **possibly clipped upstream**:
   - accumulation results carry this as a second band;
   - a watershed result carries it as `clipped_upstream`, with a warning.
4. **Accumulation** counts upstream cells, self included. The conservation check requires the
   accumulation leaving the region to equal the number of valid cells; otherwise the run fails.
5. **Watershed:** the outlet is snapped to the highest accumulation within `snapM`, and the
   snapped distance is reported. The basin is traced over reversed directions and polygonized.
   An optional AOI becomes an explicit bounded region, grown by 50 cells so edge effects fall
   outside it.
6. **Streams:** cells with accumulation at or above the threshold (in cells, also reported in
   km²). They are split into links at sources and junctions, as lines through cell centres with
   Strahler order and lengths.
7. **Disk-backed mode:** when the grids exceed the memory budget (`memoryMb`, default 512 MB),
   they live in memory-mapped files in the job's scratch directory (`memmap2`). These files count
   toward the scratch budget, and the results are identical: the test compares digests.

### 3D

The Terrain panel switches the map into a 3D scene:
- a `raster-dem` source from the chosen elevation source, set as the style's `terrain` with
  adjustable exaggeration;
- pitch allowed up to 85° (it is 0 outside 3D), with orbit, pan and tilt through MapLibre's
  controls.

**Buildings** are extruded from the public footprints (`fill-extrusion`) from zoom 15 (the
level-of-detail threshold). Heights:

| Source | Height | Colour |
| --- | --- | --- |
| mapped `height` | as mapped | warm |
| `levels` only | storeys × 3 m, labelled an estimate | blue |
| neither | drawn flat, labelled "height unknown" | grey |

The identify popup states which applies.

Tiles come from the same local sources as the 2D map. The 3D scene adds only terrain tiles, from
the same server or device, so it works fully offline. **Leaving 3D** removes the terrain, its
source and the extrusion layer from the style, which releases their GPU resources, and returns to
a flat north-up view. The gate records memory before, during and after 3D, and the orbit frame
times.

## Why

- Native hydrology removes a 425 MiB optional GPL download from the path of a common task. It
  runs inside the existing job engine, with its cancellation, budgets and recipes, and matches
  the GRASS oracle exactly on the synthetic valley.
- Asking for vertical units and resampling follows the rule of decisions 0018 and 0019: a choice
  that changes results is never silently defaulted. A DEM in feet read as metres triples its
  slopes.
- Terrain tiles from the analysis file keep one source of truth. Analysis never reads tiles.

## Consequences

- Very large basins can still exceed the local disk or the scratch budget; the run then fails
  with `disk_space`.
- The GRASS tool pack (0005) remains an option for tools Solvor does not implement. It is not
  needed for watersheds, flow or streams.
- Storey-based heights are estimates; the 3 m storey height is documented in the legend and the
  popup.
