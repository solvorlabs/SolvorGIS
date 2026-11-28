//! Hydrology on a conditioned DEM (replaces the GRASS tool pack of decision 0005 for the
//! in-app tools; its recorded results are the oracle in the tests).
//!
//! 1. **Conditioning**: Priority-Flood+ε (Barnes, Lehman and Mulla 2014). Cells on the region
//!    edge and next to NoData seed the flood; every depression is raised to its spill level plus
//!    the smallest representable increment, so every cell has a downslope path to the edge.
//! 2. **Direction**: D8 steepest descent (drop divided by 1 or √2 cell lengths), coded
//!    1 = E, 2 = SE, 4 = S, 8 = SW, 16 = W, 32 = NW, 64 = N, 128 = NE. Ties go to the first
//!    in that order.
//! 3. **Edge assumption** (as GRASS r.watershed): cells on the region edge and cells next to
//!    NoData drain *out of the region* (code 0); their flow is not routed inward. A region-edge
//!    cell whose natural steepest descent would enter the grid marks everything downstream of
//!    that entry as **possibly clipped upstream**: the true contributing area may extend beyond
//!    the region. The tools report it instead of hiding it.
//! 4. **Accumulation** counts cells draining through each cell, itself included. Conservation:
//!    the accumulation leaving the region (at code-0 cells) equals the number of valid cells.
//! 5. **Watershed**: the outlet is snapped to the cell of highest accumulation within
//!    `snapM`; the basin is every cell draining to it, written as a polygon.
//! 6. **Streams**: cells with accumulation ≥ the threshold, split into links at sources and
//!    junctions, with Strahler order, as lines through cell centres.
//!
//! Grids larger than the memory budget live in memory-mapped files in the job's scratch
//! directory (disk-backed mode), within the job's scratch budget.

use std::{
    cmp::Ordering,
    collections::{BinaryHeap, VecDeque},
    fs::File,
    marker::PhantomData,
    path::Path,
};

use gdal::{
    DriverManager,
    raster::Buffer,
    vector::{Geometry, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
};
use memmap2::MmapMut;
use serde_json::{Map, Value, json};

use super::{Dem, open_dem};
use crate::{
    analysis::{
        Ctx, JobError, LayerFile, Options, RunOutput,
        io::{self, Working, err},
        raster::{Grid, OutType, R, RasterWriter},
    },
    crs::Transformer,
    model::{FieldDef, FieldType},
};

/// D8 codes in neighbour order E, SE, S, SW, W, NW, N, NE.
pub const CODES: [u8; 8] = [1, 2, 4, 8, 16, 32, 64, 128];
const DR: [isize; 8] = [0, 1, 1, 1, 0, -1, -1, -1];
const DC: [isize; 8] = [1, 1, 0, -1, -1, -1, 0, 1];
/// Default in-memory budget before switching to disk-backed grids.
pub const DEFAULT_MEMORY_MB: u64 = 512;
/// Cells added around the area of interest so edge effects fall outside it.
pub const AOI_MARGIN_CELLS: usize = 50;

/// A grid array in memory or in a memory-mapped scratch file.
pub enum Store<T: Copy> {
    Mem(Vec<T>),
    Disk { map: MmapMut, len: usize, _file: File, _t: PhantomData<T> },
}

impl<T: Copy + Default> Store<T> {
    pub fn new(len: usize, disk: Option<&Path>) -> R<Self> {
        match disk {
            None => Ok(Store::Mem(vec![T::default(); len])),
            Some(dir) => {
                std::fs::create_dir_all(dir).map_err(err)?;
                let path = dir.join(format!("grid-{}.bin", ulid::Ulid::generate()));
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&path)
                    .map_err(err)?;
                file.set_len((len.max(1) * std::mem::size_of::<T>()) as u64).map_err(err)?;
                // SAFETY: the file is private to this job and sized for `len` elements; it is
                // zero-filled, which is the default for the numeric types used here.
                let map = unsafe { MmapMut::map_mut(&file) }.map_err(err)?;
                Ok(Store::Disk { map, len, _file: file, _t: PhantomData })
            }
        }
    }
    pub fn s(&self) -> &[T] {
        match self {
            Store::Mem(v) => v,
            // SAFETY: page-aligned mapping of exactly `len` elements of a plain numeric type.
            Store::Disk { map, len, .. } => unsafe {
                std::slice::from_raw_parts(map.as_ptr() as *const T, *len)
            },
        }
    }
    pub fn m(&mut self) -> &mut [T] {
        match self {
            Store::Mem(v) => v,
            // SAFETY: as above, with exclusive access through `&mut self`.
            Store::Disk { map, len, .. } => unsafe {
                std::slice::from_raw_parts_mut(map.as_mut_ptr() as *mut T, *len)
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Cell(f64, u32);
impl Eq for Cell {}
impl Ord for Cell {
    fn cmp(&self, o: &Self) -> Ordering {
        // Min-heap on elevation, then on index for determinism.
        o.0.total_cmp(&self.0).then_with(|| o.1.cmp(&self.1))
    }
}
impl PartialOrd for Cell {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

fn next_up(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x == 0.0 {
        return f64::from_bits(1);
    }
    let b = x.to_bits();
    f64::from_bits(if x > 0.0 { b + 1 } else { b - 1 })
}

/// A conditioned DEM with directions and accumulation.
pub struct Hydro {
    pub grid: Grid,
    pub z: Store<f64>,
    pub dir: Store<u8>,
    pub acc: Store<u32>,
    /// 1 where the upstream area may be clipped by the region edge.
    pub clipped: Store<u8>,
    pub valid: u64,
    pub filled_cells: u64,
    pub max_fill_m: f64,
    pub disk: bool,
    pub conservation: (u64, u64),
}

impl Hydro {
    pub fn w(&self) -> usize {
        self.grid.width
    }
    fn neighbour(&self, i: usize, k: usize) -> Option<usize> {
        let (w, h) = (self.grid.width as isize, self.grid.height as isize);
        let (r, c) = ((i as isize) / w, (i as isize) % w);
        let (nr, nc) = (r + DR[k], c + DC[k]);
        (nr >= 0 && nc >= 0 && nr < h && nc < w).then(|| (nr * w + nc) as usize)
    }
    pub fn downstream(&self, i: usize) -> Option<usize> {
        let d = self.dir.s()[i];
        CODES.iter().position(|c| *c == d).and_then(|k| self.neighbour(i, k))
    }
    /// Cell centre in the grid CRS.
    pub fn centre(&self, i: usize) -> (f64, f64) {
        let (r, c) = (i / self.w(), i % self.w());
        (
            self.grid.gt[0] + (c as f64 + 0.5) * self.grid.gt[1],
            self.grid.gt[3] + (r as f64 + 0.5) * self.grid.gt[5],
        )
    }
    pub fn cell_area(&self) -> f64 {
        (self.grid.gt[1] * self.grid.gt[5]).abs()
    }
}

/// Condition the DEM, derive D8 directions and accumulation.
pub fn analyse(dem: &Dem, memory_mb: u64, ctx: &mut Ctx) -> R<Hydro> {
    let g = dem.grid().clone();
    let n = g.cells() as usize;
    if n > u32::MAX as usize {
        return Err(JobError::new("invalid_input", "the grid is too large for one hydrology run")
            .action("Use a smaller area."));
    }
    // f64 elevation, u8 direction, u32 accumulation, u8 flags and closed set: 15 bytes per cell.
    let need = n as u64 * 15;
    let disk_dir = ctx.scratch.join("hydro-grids");
    let disk = need > memory_mb << 20;
    let spill = disk.then_some(disk_dir.as_path());
    let mut z = Store::<f64>::new(n, spill)?;
    let on = dem.on_grid(&ctx.scratch.clone())?;
    ctx.stage("reading the DEM", Some(g.height as u64));
    for (row0, rows) in crate::analysis::raster::strips(&g, ctx, "reading the DEM") {
        let v = on.read(1, row0, rows, g.width, false)?;
        let zs = z.m();
        for (k, x) in v.iter().enumerate() {
            zs[row0 * g.width + k] = x * dem.z_to_m;
        }
        ctx.step((row0 + rows) as u64)?;
        ctx.check_scratch()?;
    }
    let mut h = Hydro {
        grid: g.clone(),
        z,
        dir: Store::new(n, spill)?,
        acc: Store::new(n, spill)?,
        clipped: Store::new(n, spill)?,
        valid: 0,
        filled_cells: 0,
        max_fill_m: 0.0,
        disk,
        conservation: (0, 0),
    };
    let mut closed = Store::<u8>::new(n, spill)?;
    let valid = |z: &[f64], i: usize| z[i].is_finite();
    // Seeds: valid cells on the edge or next to NoData.
    let mut edge = Store::<u8>::new(n, spill)?;
    let mut heap = BinaryHeap::new();
    {
        let zs = h.z.s();
        let es = edge.m();
        let cs = closed.m();
        for i in 0..n {
            if !valid(zs, i) {
                cs[i] = 1;
                continue;
            }
            h.valid += 1;
            let on_edge = (0..8).any(|k| h.neighbour(i, k).is_none_or(|j| !zs[j].is_finite()));
            if on_edge {
                es[i] = 1;
                cs[i] = 1;
                heap.push(Cell(zs[i], i as u32));
            }
        }
    }
    ctx.stage("filling depressions", Some(h.valid));
    let mut done = 0u64;
    while let Some(Cell(zc, c)) = heap.pop() {
        done += 1;
        if done.is_multiple_of(65_536) {
            ctx.step(done)?;
        }
        for k in 0..8 {
            let Some(j) = h.neighbour(c as usize, k) else { continue };
            if closed.s()[j] == 1 {
                continue;
            }
            closed.m()[j] = 1;
            let zj = h.z.s()[j];
            if zj <= zc {
                let nz = next_up(zc);
                if nz - zj > 1e-9 {
                    h.filled_cells += 1;
                    h.max_fill_m = h.max_fill_m.max(nz - zj);
                }
                h.z.m()[j] = nz;
                heap.push(Cell(nz, j as u32));
            } else {
                heap.push(Cell(zj, j as u32));
            }
        }
    }
    drop(closed);
    // D8 directions; edge cells drain out of the region (0); NoData stays 255.
    ctx.stage("flow directions", Some(n as u64));
    let (dx, dy) = (g.gt[1].abs(), g.gt[5].abs());
    let diag = dx.hypot(dy);
    let dist = [dx, diag, dy, diag, dx, diag, dy, diag];
    let mut indeg = Store::<u8>::new(n, spill)?;
    for i in 0..n {
        let zs = h.z.s();
        if !zs[i].is_finite() {
            h.dir.m()[i] = 255;
            continue;
        }
        if edge.s()[i] == 1 {
            h.dir.m()[i] = 0;
            continue;
        }
        let mut best = (0.0, usize::MAX);
        for (k, dk) in dist.iter().enumerate() {
            let Some(j) = h.neighbour(i, k) else { continue };
            let s = (zs[i] - zs[j]) / dk;
            if s > best.0 {
                best = (s, k);
            }
        }
        if best.1 == usize::MAX {
            return Err(JobError::new("internal", "a conditioned cell has no downslope neighbour"));
        }
        h.dir.m()[i] = CODES[best.1];
        if let Some(j) = h.neighbour(i, best.1) {
            indeg.m()[j] = indeg.s()[j].saturating_add(1);
        }
        if i.is_multiple_of(262_144) {
            ctx.step(i as u64)?;
        }
    }
    // Edge cells whose natural descent enters the grid flag possibly clipped upstream areas.
    for i in 0..n {
        if edge.s()[i] != 1 {
            continue;
        }
        let zs = h.z.s();
        let mut best = (0.0, usize::MAX);
        for (k, dk) in dist.iter().enumerate() {
            let Some(j) = h.neighbour(i, k) else { continue };
            if !zs[j].is_finite() || edge.s()[j] == 1 {
                continue;
            }
            let s = (zs[i] - zs[j]) / dk;
            if s > best.0 {
                best = (s, k);
            }
        }
        if best.1 != usize::MAX
            && let Some(j) = h.neighbour(i, best.1)
        {
            h.clipped.m()[j] = 1;
        }
    }
    drop(edge);
    // Accumulation in topological order (cells with no inflow first).
    ctx.stage("flow accumulation", Some(h.valid));
    let mut q: VecDeque<u32> = VecDeque::new();
    for i in 0..n {
        if h.dir.s()[i] != 255 {
            h.acc.m()[i] = 1;
            if indeg.s()[i] == 0 {
                q.push_back(i as u32);
            }
        }
    }
    let mut seen = 0u64;
    let (mut out_acc, mut out_cells) = (0u64, 0u64);
    while let Some(c) = q.pop_front() {
        let c = c as usize;
        seen += 1;
        if seen.is_multiple_of(262_144) {
            ctx.step(seen)?;
        }
        match h.downstream(c) {
            Some(j) => {
                let a = h.acc.s()[c];
                h.acc.m()[j] += a;
                if h.clipped.s()[c] == 1 {
                    h.clipped.m()[j] = 1;
                }
                let d = indeg.s()[j] - 1;
                indeg.m()[j] = d;
                if d == 0 {
                    q.push_back(j as u32);
                }
            }
            None => {
                out_acc += h.acc.s()[c] as u64;
                out_cells += 1;
            }
        }
    }
    let _ = out_cells;
    h.conservation = (out_acc, h.valid);
    if seen != h.valid || out_acc != h.valid {
        return Err(JobError::new(
            "internal",
            format!("flow routing lost cells ({out_acc} of {} leave the region)", h.valid),
        ));
    }
    ctx.check_scratch()?;
    Ok(h)
}

fn record(h: &Hydro, dem: &Dem, memory_mb: u64) -> Map<String, Value> {
    let mut s = Map::new();
    s.insert("conditioning".into(), json!("Priority-Flood+ε (Barnes et al. 2014)"));
    s.insert(
        "flowAlgorithm".into(),
        json!(
            "D8 steepest descent; codes 1=E 2=SE 4=S 8=SW 16=W 32=NW 64=N 128=NE, 0 = drains off the region"
        ),
    );
    s.insert("edgeAssumption".into(), json!("region-edge and NoData-adjacent cells drain out of the region; inflow they would send inward is flagged as possibly clipped upstream"));
    s.insert("region".into(), h.grid.to_json());
    s.insert("validCells".into(), json!(h.valid));
    s.insert("filledCells".into(), json!(h.filled_cells));
    s.insert("maxFillM".into(), json!(h.max_fill_m));
    s.insert("diskBacked".into(), json!(h.disk));
    s.insert("memoryBudgetMb".into(), json!(memory_mb));
    s.insert("conservation".into(), json!({"cellsLeavingRegion": h.conservation.0, "validCells": h.conservation.1, "balanced": h.conservation.0 == h.conservation.1}));
    s.insert("verticalUnits".into(), json!(dem.units));
    if let Some((crs, m)) = &dem.resampled {
        s.insert("resampledTo".into(), json!({"crs": crs, "method": m}));
    }
    s
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HydroOutput {
    Filled,
    Direction,
    Accumulation,
}

/// Raster outputs: the conditioned DEM, D8 directions, or accumulation (+ clipped flag band).
pub fn raster_output(
    input: &LayerFile,
    what: HydroOutput,
    memory_mb: Option<u64>,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let mem = memory_mb.unwrap_or(DEFAULT_MEMORY_MB);
    let dem = open_dem(input, o, AOI_MARGIN_CELLS, &ctx.scratch.clone())?;
    let h = analyse(&dem, mem, ctx)?;
    let g = &h.grid;
    let w = g.width;
    let mut stats = record(&h, &dem, mem);
    let (names, ty): (Vec<String>, OutType) = match what {
        HydroOutput::Filled => (vec!["conditioned elevation (m)".into()], OutType::Float),
        HydroOutput::Direction => {
            (vec!["D8 direction".into()], OutType::Keep(gdal::raster::GdalDataType::UInt8, 255.0))
        }
        HydroOutput::Accumulation => {
            (vec!["upstream cells".into(), "possibly clipped upstream".into()], OutType::Float)
        }
    };
    let mut wr = RasterWriter::create(out, g, &names, ty)?;
    for (row0, rows) in crate::analysis::raster::strips(g, ctx, "writing") {
        let range = row0 * w..(row0 + rows) * w;
        match what {
            HydroOutput::Filled => {
                let v: Vec<f64> = h.z.s()[range].to_vec();
                wr.write(1, row0, rows, &v)?;
            }
            HydroOutput::Direction => {
                let v: Vec<f64> =
                    h.dir.s()[range].iter().map(|d| if *d == 255 { f64::NAN } else { *d as f64 }).collect();
                wr.write(1, row0, rows, &v)?;
            }
            HydroOutput::Accumulation => {
                let dirs = &h.dir.s()[range.clone()];
                let v: Vec<f64> = h.acc.s()[range.clone()]
                    .iter()
                    .zip(dirs)
                    .map(|(a, d)| if *d == 255 { f64::NAN } else { *a as f64 })
                    .collect();
                let f: Vec<f64> = h.clipped.s()[range]
                    .iter()
                    .zip(dirs)
                    .map(|(c, d)| if *d == 255 { f64::NAN } else { *c as f64 })
                    .collect();
                wr.write(1, row0, rows, &v)?;
                wr.write(2, row0, rows, &f)?;
            }
        }
        ctx.step((row0 + rows) as u64)?;
    }
    if what == HydroOutput::Filled {
        wr.band_meta(1, 1.0, 0.0, "m")?;
    }
    if what == HydroOutput::Accumulation {
        let flagged = h.clipped.s().iter().zip(h.dir.s()).filter(|(c, d)| **c == 1 && **d != 255).count();
        stats.insert("cellsWithClippedUpstream".into(), json!(flagged));
        stats.insert("maxUpstreamCells".into(), json!(h.acc.s().iter().copied().max().unwrap_or(0)));
        stats.insert(
            "maxUpstreamAreaKm2".into(),
            json!(h.acc.s().iter().copied().max().unwrap_or(0) as f64 * h.cell_area() / 1e6),
        );
    }
    wr.finish(stats, vec![])
}

/// Polygonize a 0/1 mask on the grid into one (multi)polygon.
fn polygonize(g: &Grid, mask: &[u8]) -> R<Geometry> {
    let mem = DriverManager::get_driver_by_name("MEM").map_err(err)?;
    let mut ds = mem.create_with_band_type::<u8, _>("", g.width, g.height, 1).map_err(err)?;
    ds.set_geo_transform(&g.gt).map_err(err)?;
    let mut buf = Buffer::new((g.width, g.height), mask.to_vec());
    ds.rasterband(1).map_err(err)?.write((0, 0), (g.width, g.height), &mut buf).map_err(err)?;
    let vmem = DriverManager::get_driver_by_name("Memory").map_err(err)?;
    let mut vds = vmem.create_vector_only("").map_err(err)?;
    let lyr = vds
        .create_layer(LayerOptions {
            name: "p",
            srs: None,
            ty: OGRwkbGeometryType::wkbPolygon,
            options: None,
        })
        .map_err(err)?;
    lyr.create_defn_fields(&[("v", OGRFieldType::OFTInteger)]).map_err(err)?;
    let band = ds.rasterband(1).map_err(err)?;
    // SAFETY: valid band (also used as its own mask) and layer handles.
    let e = unsafe {
        gdal_sys::GDALPolygonize(
            band.c_rasterband(),
            band.c_rasterband(),
            lyr.c_layer(),
            0,
            std::ptr::null_mut(),
            None,
            std::ptr::null_mut(),
        )
    };
    if e != gdal_sys::CPLErr::CE_None {
        return Err(JobError::new("internal", "polygonizing the basin failed"));
    }
    let mut lyr = vds.layer(0).map_err(err)?;
    let parts: Vec<Geometry> = lyr.features().filter_map(|f| f.geometry().cloned()).collect();
    let refs: Vec<&Geometry> = parts.iter().collect();
    crate::geom::union_all(&refs)
        .map_err(err)?
        .ok_or_else(|| JobError::new("internal", "the basin has no cells"))
}

pub fn watershed(
    input: &LayerFile,
    outlet: [f64; 2],
    snap_m: f64,
    memory_mb: Option<u64>,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let mem = memory_mb.unwrap_or(DEFAULT_MEMORY_MB);
    let dem = open_dem(input, o, AOI_MARGIN_CELLS, &ctx.scratch.clone())?;
    let h = analyse(&dem, mem, ctx)?;
    let g = h.grid.clone();
    let (x, y) = Transformer::new("EPSG:4326", &g.crs, None)
        .and_then(|t| t.point(outlet[0], outlet[1]))
        .map_err(err)?;
    let (c0, r0) = g.pixel(x, y).ok_or_else(|| {
        JobError::new("invalid_input", "the outlet is outside the DEM (or the chosen area)")
            .action("Click an outlet inside the DEM.")
    })?;
    // Snap to the highest accumulation within the radius (cell centres).
    let rad = (snap_m / g.gt[1].abs()).ceil() as isize;
    let w = g.width as isize;
    let mut best = (0u32, r0 * g.width + c0, 0.0f64);
    for dr in -rad..=rad {
        for dc in -rad..=rad {
            let (r, c) = (r0 as isize + dr, c0 as isize + dc);
            if r < 0 || c < 0 || r >= g.height as isize || c >= w {
                continue;
            }
            let i = (r * w + c) as usize;
            let (cx, cy) = h.centre(i);
            let d = (cx - x).hypot(cy - y);
            if d <= snap_m.max(0.0) + 1e-9 || (dr == 0 && dc == 0) {
                let a = if h.dir.s()[i] == 255 { 0 } else { h.acc.s()[i] };
                if a > best.0 || (a == best.0 && d < best.2) {
                    best = (a, i, d);
                }
            }
        }
    }
    let (acc, outlet_cell, snapped) = best;
    if acc == 0 {
        return Err(JobError::new("invalid_input", "the outlet falls on NoData"));
    }
    // Upstream search over reversed directions.
    ctx.stage("tracing the basin", None);
    let n = g.cells() as usize;
    let mut mask = vec![0u8; n];
    let mut q = VecDeque::from([outlet_cell]);
    mask[outlet_cell] = 1;
    let mut cells = 0u64;
    let mut clipped = false;
    while let Some(c) = q.pop_front() {
        cells += 1;
        clipped |= h.clipped.s()[c] == 1;
        for k in 0..8 {
            let Some(j) = h.neighbour(c, k) else { continue };
            if mask[j] == 0 && h.downstream(j) == Some(c) {
                mask[j] = 1;
                q.push_back(j);
            }
        }
    }
    let poly = polygonize(&g, &mask)?;
    let area = poly.area();
    let (ox, oy) = h.centre(outlet_cell);
    let ext = Transformer::new(&g.crs, "EPSG:4326", None).and_then(|t| t.bbox(g.extent())).map_err(err)?;
    let working = Working { def: g.crs.clone(), kind: "native", aoi: ext };
    let fields = vec![
        FieldDef { name: "cells".into(), ty: FieldType::Integer },
        FieldDef { name: "area_m2".into(), ty: FieldType::Real },
        FieldDef { name: "outlet_x".into(), ty: FieldType::Real },
        FieldDef { name: "outlet_y".into(), ty: FieldType::Real },
        FieldDef { name: "snapped_m".into(), ty: FieldType::Real },
        FieldDef { name: "clipped_upstream".into(), ty: FieldType::Integer },
    ];
    let mut wr = io::Writer::create(out, fields, &working, &g.crs, None)?;
    wr.write(
        Some(&poly),
        &[json!(cells), json!(area), json!(ox), json!(oy), json!(snapped), json!(clipped as i64)],
    )?;
    let mut stats = record(&h, &dem, mem);
    stats.insert("basinCells".into(), json!(cells));
    stats.insert("basinAreaM2".into(), json!(cells as f64 * h.cell_area()));
    stats.insert("polygonAreaM2".into(), json!(area));
    stats.insert("outlet".into(), json!({"requested": outlet, "snappedCell": [outlet_cell % g.width, outlet_cell / g.width], "snappedM": snapped, "upstreamCells": acc}));
    stats.insert("clippedUpstream".into(), json!(clipped));
    let warnings = if clipped {
        vec!["part of the basin's upstream area may lie outside the analysed region; enlarge the area to include it".into()]
    } else {
        vec![]
    };
    io::vector_output(wr, &working, stats, warnings)
}

pub fn streams(
    input: &LayerFile,
    threshold: u32,
    memory_mb: Option<u64>,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if threshold < 2 {
        return Err(JobError::new("invalid_input", "the stream threshold must be at least 2 cells"));
    }
    let mem = memory_mb.unwrap_or(DEFAULT_MEMORY_MB);
    let dem = open_dem(input, o, AOI_MARGIN_CELLS, &ctx.scratch.clone())?;
    let h = analyse(&dem, mem, ctx)?;
    let g = h.grid.clone();
    let n = g.cells() as usize;
    let is_stream = |i: usize| h.dir.s()[i] != 255 && h.acc.s()[i] >= threshold;
    // Upstream stream counts.
    let mut ups = vec![0u8; n];
    for i in 0..n {
        if is_stream(i)
            && let Some(j) = h.downstream(i)
            && is_stream(j)
        {
            ups[j] = ups[j].saturating_add(1);
        }
    }
    // Strahler order in topological order of stream cells.
    let mut order = vec![0u8; n];
    let mut maxin = vec![(0u8, 0u8); n];
    let mut pending: Vec<u8> = ups.clone();
    let mut q: VecDeque<usize> = (0..n).filter(|i| is_stream(*i) && ups[*i] == 0).collect();
    let mut topo = Vec::new();
    while let Some(c) = q.pop_front() {
        let (m, cnt) = maxin[c];
        order[c] = if cnt == 0 {
            1
        } else if cnt >= 2 {
            m + 1
        } else {
            m
        };
        topo.push(c);
        if let Some(j) = h.downstream(c)
            && is_stream(j)
        {
            let o = order[c];
            let e = &mut maxin[j];
            match o.cmp(&e.0) {
                Ordering::Greater => *e = (o, 1),
                Ordering::Equal => e.1 += 1,
                Ordering::Less => {}
            }
            pending[j] -= 1;
            if pending[j] == 0 {
                q.push_back(j);
            }
        }
    }
    // Links start at sources and just below junctions.
    let ext = Transformer::new(&g.crs, "EPSG:4326", None).and_then(|t| t.bbox(g.extent())).map_err(err)?;
    let working = Working { def: g.crs.clone(), kind: "native", aoi: ext };
    let fields = vec![
        FieldDef { name: "link".into(), ty: FieldType::Integer },
        FieldDef { name: "strahler".into(), ty: FieldType::Integer },
        FieldDef { name: "up_cells".into(), ty: FieldType::Integer },
        FieldDef { name: "length_m".into(), ty: FieldType::Real },
    ];
    let mut wr = io::Writer::create(out, fields, &working, &g.crs, None)?;
    let starts: Vec<usize> = topo.iter().copied().filter(|&i| ups[i] == 0 || ups[i] >= 2).collect();
    let mut total = 0.0;
    let mut links = 0u64;
    for (k, &s) in starts.iter().enumerate() {
        let mut pts = vec![h.centre(s)];
        let mut c = s;
        loop {
            match h.downstream(c) {
                Some(j) if is_stream(j) => {
                    pts.push(h.centre(j));
                    if ups[j] >= 2 {
                        break;
                    }
                    c = j;
                }
                _ => break,
            }
        }
        if pts.len() < 2 {
            continue;
        }
        let wkt = format!(
            "LINESTRING({})",
            pts.iter().map(|(x, y)| format!("{x} {y}")).collect::<Vec<_>>().join(",")
        );
        let line = Geometry::from_wkt(&wkt).map_err(err)?;
        let len = line.length();
        total += len;
        links += 1;
        let end = pts.len() - 1;
        let _ = end;
        wr.write(
            Some(&line),
            &[json!(k + 1), json!(order[s]), json!(h.acc.s()[c]), json!((len * 1000.0).round() / 1000.0)],
        )?;
    }
    let mut stats = record(&h, &dem, mem);
    stats.insert("thresholdCells".into(), json!(threshold));
    stats.insert("thresholdKm2".into(), json!(threshold as f64 * h.cell_area() / 1e6));
    stats.insert("links".into(), json!(links));
    stats.insert("totalLengthM".into(), json!(total));
    stats.insert("maxStrahler".into(), json!(order.iter().copied().max().unwrap_or(0)));
    io::vector_output(wr, &working, stats, vec![])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_up_is_strictly_greater() {
        for x in [-5.0, -0.0, 0.0, 1e-300, 100.0] {
            assert!(next_up(x) > x);
        }
    }

    #[test]
    fn disk_store_round_trips() {
        let d = std::env::temp_dir().join(format!("solvor-store-{}", ulid::Ulid::generate()));
        let mut s = Store::<f64>::new(1000, Some(&d)).unwrap();
        s.m()[999] = 3.5;
        assert_eq!(s.s()[999], 3.5);
        assert_eq!(s.s()[0], 0.0);
    }
}
