# 0005 — Hydrology: GRASS r.watershed as an optional tool pack

**Status:** Accepted with conditions (size and distribution review) · 2026-11-19

## Decision

- Watershed processing runs **GRASS 8.5** (`r.watershed -s -m`: single-flow D8 with
  disk-swap segment mode bounded by `memory`; then `r.water.outlet`, `r.thin`, `r.to.vect`)
  in a temporary project, as a separate process (`workers/hydrology/watershed_job.py`).
- **Edge convention.** r.watershed treats region-boundary cells as draining out of the
  region. Their contribution is not propagated, and downstream cells get *negative*
  accumulation to flag a possibly clipped upstream area. Solvor jobs therefore **buffer the
  analysis region beyond the AOI** with real elevations, evaluate on the AOI, and report
  "clipped upstream area" from the negative-accumulation mask. They never hide it.
- The conda-forge Windows GRASS build ships no SQLite DBMI driver. Vector outputs are written
  without attribute tables (`r.to.vect -t`), which is all the job needs.
- **Distribution.** GRASS is GPL-2.0-or-later. It is shipped only as a separately downloaded,
  separately signed **optional tool pack**, never linked into the app, with source-offer
  notices. Built with `pixi-pack` as a self-extracting installer.

## Evidence (measured by `pixi run bench`; `.build/evidence/proofs/hydrology-proof.json`)

- **Synthetic valley oracle (21×21 AOI plus 1-cell ring):**
  - D8 codes: 8 (E) west of the floor, 4 (W) east of it, 6 (S) on the floor.
  - Upstream counts on the floor are exactly 21·(r+1), and the outlet collects 441.
  - The basin at the outlet is 441 cells = 44,100 m².
  - The extracted stream lies exactly on x = 600105 with a length of 200 m.
- **Real DEM** (Copernicus 30 m around Fiesole, 230×276 cells after `r.import` to UTM 32N):
  132 basins, maximum upstream area 17.79 km², watershed step 0.15 s in disk mode with
  50 MB memory. Conservation checks pass.
- **No pre-existing GRASS needed.** The pack installs from `solvor-hydrology-win-64.ps1` into
  a fresh directory, and both jobs pass with PATH limited to the pack plus Windows system
  directories.
- **Size problem.** The installer is 425 MiB and the installed footprint 1.36 GiB, because the
  full GRASS runtime includes GUI and Python stacks.

## Conditions before Phase 5 depends on it

1. Trim the pack to the modules used (r.watershed, r.water.outlet, r.thin, r.to.vect, r.import,
   r.out.gdal, v.out.ogr), with no GUI or wxPython. Target under 150 MiB installed, measured
   per platform.
2. Get a distribution review of GPL pack delivery and source availability.
3. Clean-machine builds on Linux and macOS.
4. Record the disk use gate (scratch high-water) on a pinned basin benchmark.
