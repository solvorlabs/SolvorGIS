//! Kernel density estimation onto a grid in the working CRS.
//!
//! The grid is computed in row bands. Each band takes the points within one bandwidth of it
//! (an overlap equal to the kernel radius), so values are exact across band edges. Output is
//! points (or weight) per km²; cells outside an optional mask polygon layer are NoData.

use std::path::Path;

use gdal::{
    DriverManager, GeoTransform,
    raster::{Buffer, RasterCreationOptions, rasterize},
    spatial_ref::{AxisMappingStrategy, SpatialRef},
    vector::Geometry,
};
use rstar::{AABB, RTree, primitives::GeomWithData};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{
    Ctx, JobError, Kernel, LayerFile, Options, RunOutput,
    io::{self, R, err},
};
use crate::{crs::Transformer, geom};

pub const NODATA: f64 = -9999.0;
const BAND_ROWS: usize = 256;
const MAX_CELLS: u64 = 2_000_000_000;

pub struct KdeParams {
    pub bandwidth_m: f64,
    pub cell_m: f64,
    pub kernel: Kernel,
    pub weight_field: Option<String>,
    pub extent: Option<[f64; 4]>,
}

/// Kernel value per m² at squared distance `d2` (0 outside the support).
pub fn kernel_value(k: Kernel, h: f64, d2: f64) -> f64 {
    match k {
        Kernel::Quartic => {
            let u = d2 / (h * h);
            if u >= 1.0 { 0.0 } else { 3.0 / (std::f64::consts::PI * h * h) * (1.0 - u) * (1.0 - u) }
        }
        Kernel::Gaussian => {
            if d2 > 9.0 * h * h {
                0.0
            } else {
                (-d2 / (2.0 * h * h)).exp() / (2.0 * std::f64::consts::PI * h * h)
            }
        }
    }
}

fn support(k: Kernel, h: f64) -> f64 {
    match k {
        Kernel::Quartic => h,
        Kernel::Gaussian => 3.0 * h,
    }
}

pub fn kde(
    input: &LayerFile,
    mask: Option<&LayerFile>,
    p: &KdeParams,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if !(p.bandwidth_m.is_finite() && p.bandwidth_m > 0.0 && p.cell_m.is_finite() && p.cell_m > 0.0) {
        return Err(JobError::new(
            "invalid_input",
            "the bandwidth and cell size must be positive distances in metres",
        ));
    }
    let mut files = vec![(input, "input")];
    if let Some(m) = mask {
        files.push((m, "mask"));
    }
    let (w, layers) = io::load_all(&files, o, ctx)?;
    let pts_layer = &layers[0];
    let wi = match &p.weight_field {
        Some(f) => Some(
            pts_layer
                .fields
                .iter()
                .position(|x| &x.name == f)
                .ok_or_else(|| JobError::new("invalid_input", format!("unknown weight field \"{f}\"")))?,
        ),
        None => None,
    };
    let mut pts: Vec<([f64; 2], f64)> = Vec::new();
    for f in &pts_layer.feats {
        let Some(g) = &f.geom else { continue };
        let c = if geom::dim(g) == 0 && g.point_count() == 1 {
            g.get_point(0)
        } else {
            geom::centroid(g).map_err(err)?.get_point(0)
        };
        let wt = match wi {
            Some(i) => f.props.get(&pts_layer.fields[i].name).and_then(Value::as_f64).unwrap_or(0.0),
            None => 1.0,
        };
        pts.push(([c.0, c.1], wt));
    }
    if pts.is_empty() {
        return Err(JobError::new(
            "invalid_input",
            format!("{} has no points in the chosen area", pts_layer.label),
        ));
    }
    let r = support(p.kernel, p.bandwidth_m);
    let ext = match p.extent {
        Some(e) => Transformer::new("EPSG:4326", &w.def, Some(e)).and_then(|t| t.bbox(e)).map_err(err)?,
        None => {
            let (mut b0, mut b1, mut b2, mut b3) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for (c, _) in &pts {
                b0 = b0.min(c[0]);
                b1 = b1.min(c[1]);
                b2 = b2.max(c[0]);
                b3 = b3.max(c[1]);
            }
            [b0 - r, b1 - r, b2 + r, b3 + r]
        }
    };
    let c = p.cell_m;
    let x0 = (ext[0] / c).floor() * c;
    let y1 = (ext[3] / c).ceil() * c;
    let cols = (((ext[2] - x0) / c).ceil() as usize).max(1);
    let rows = (((y1 - ext[1]) / c).ceil() as usize).max(1);
    if cols as u64 * rows as u64 > MAX_CELLS {
        return Err(JobError::new(
            "invalid_input",
            format!("the grid would have {cols} × {rows} cells; use a larger cell size or a smaller area"),
        ));
    }
    // Scratch estimate: Float32 cells, about a third after DEFLATE on sparse grids.
    let estimate = cols as u64 * rows as u64 * 4 / 3;
    if estimate > ctx.scratch_budget {
        return Err(JobError::new(
            "disk_space",
            format!(
                "the density grid needs about {} MB of scratch space; the budget is {} MB",
                estimate >> 20,
                ctx.scratch_budget >> 20
            ),
        )
        .action("Use a larger cell size or a smaller area, or raise the scratch budget."));
    }
    let tree: RTree<GeomWithData<[f64; 2], usize>> =
        RTree::bulk_load(pts.iter().enumerate().map(|(i, (c, _))| GeomWithData::new(*c, i)).collect());
    let mask_layer = layers.get(1);
    let mask_tree = mask_layer.map(|m| io::index(&m.feats));
    let path = out.join("result.tif");
    let _ = std::fs::remove_file(&path);
    let opts = RasterCreationOptions::from_iter([
        "TILED=YES",
        "COMPRESS=DEFLATE",
        "PREDICTOR=3",
        "BIGTIFF=IF_SAFER",
        "BLOCKXSIZE=256",
        "BLOCKYSIZE=256",
    ]);
    let drv = DriverManager::get_driver_by_name("GTiff").map_err(err)?;
    let mut ds =
        drv.create_with_band_type_with_options::<f32, _>(&path, cols, rows, 1, &opts).map_err(err)?;
    let gt: GeoTransform = [x0, c, 0.0, y1, 0.0, -c];
    ds.set_geo_transform(&gt).map_err(err)?;
    let mut srs = SpatialRef::from_definition(&w.def).map_err(err)?;
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    ds.set_spatial_ref(&srs).map_err(err)?;
    ds.rasterband(1).map_err(err)?.set_no_data_value(Some(NODATA)).map_err(err)?;
    let mem = DriverManager::get_driver_by_name("MEM").map_err(err)?;
    let h = p.bandwidth_m;
    let mut hasher = Sha256::new();
    let (mut max, mut total, mut masked) = (0f64, 0f64, 0u64);
    ctx.stage("density", Some(rows as u64));
    let mut row0 = 0usize;
    while row0 < rows {
        ctx.step(row0 as u64)?;
        let nrows = BAND_ROWS.min(rows - row0);
        let top = y1 - row0 as f64 * c;
        let bottom = top - nrows as f64 * c;
        let mut acc = vec![0f64; nrows * cols];
        let env = AABB::from_corners([x0 - r, bottom - r], [x0 + cols as f64 * c + r, top + r]);
        let mut hits: Vec<usize> = tree.locate_in_envelope(&env).map(|q| q.data).collect();
        hits.sort_unstable();
        for (k, i) in hits.into_iter().enumerate() {
            // A safe boundary inside dense bands too: cancellation never waits for a whole band.
            if k % 512 == 511 {
                ctx.check()?;
            }
            let ([px, py], wt) = pts[i];
            if wt == 0.0 {
                continue;
            }
            let c0 = (((px - r - x0) / c).floor().max(0.0)) as usize;
            let c1 = ((((px + r - x0) / c).ceil()) as usize).min(cols);
            let r0 = (((top - (py + r)) / c).floor().max(0.0)) as usize;
            let r1 = ((((top - (py - r)) / c).ceil()).max(0.0) as usize).min(nrows);
            for rr in r0..r1 {
                let cy = top - (rr as f64 + 0.5) * c;
                let dy2 = (cy - py) * (cy - py);
                for cc in c0..c1 {
                    let cx = x0 + (cc as f64 + 0.5) * c;
                    let v = kernel_value(p.kernel, h, (cx - px) * (cx - px) + dy2);
                    if v > 0.0 {
                        acc[rr * cols + cc] += wt * v;
                    }
                }
            }
        }
        let mut inside = vec![1u8; nrows * cols];
        if let (Some(m), Some(mt)) = (mask_layer, &mask_tree) {
            let band_env = [x0, bottom, x0 + cols as f64 * c, top];
            let probe = Geometry::from_wkt(&format!(
                "POLYGON(({a} {b},{cc} {b},{cc} {d},{a} {d},{a} {b}))",
                a = band_env[0],
                b = band_env[1],
                cc = band_env[2],
                d = band_env[3]
            ))
            .map_err(err)?;
            let geoms: Vec<Geometry> =
                io::candidates(mt, &probe, 0.0).into_iter().filter_map(|j| m.feats[j].geom.clone()).collect();
            let mut md = mem.create_with_band_type::<u8, _>("", cols, nrows, 1).map_err(err)?;
            md.set_geo_transform(&[x0, c, 0.0, top, 0.0, -c]).map_err(err)?;
            if !geoms.is_empty() {
                rasterize(&mut md, &[1], &geoms, &vec![1.0; geoms.len()], None).map_err(err)?;
            }
            let buf = md
                .rasterband(1)
                .map_err(err)?
                .read_as::<u8>((0, 0), (cols, nrows), (cols, nrows), None)
                .map_err(err)?;
            inside = buf.data().to_vec();
        }
        let mut out_band: Vec<f32> = Vec::with_capacity(nrows * cols);
        for (k, v) in acc.iter().enumerate() {
            if inside[k] == 0 {
                masked += 1;
                out_band.push(NODATA as f32);
            } else {
                let d = v * 1.0e6; // per m² → per km²
                max = max.max(d);
                total += v * c * c;
                out_band.push(d as f32);
            }
        }
        for v in &out_band {
            hasher.update(v.to_le_bytes());
        }
        let mut buf = Buffer::new((cols, nrows), out_band);
        ds.rasterband(1).map_err(err)?.write((0, row0 as isize), (cols, nrows), &mut buf).map_err(err)?;
        row0 += nrows;
        ctx.check_scratch()?;
    }
    ds.flush_cache().map_err(err)?;
    drop(ds);
    let mut stats = Map::new();
    stats.insert("points".into(), json!(pts.len()));
    stats.insert("columns".into(), json!(cols));
    stats.insert("rows".into(), json!(rows));
    stats.insert("cellM".into(), json!(c));
    stats.insert("bandwidthM".into(), json!(h));
    stats.insert("kernel".into(), json!(p.kernel));
    stats.insert(
        "units".into(),
        json!(if p.weight_field.is_some() { "weight per km²" } else { "points per km²" }),
    );
    stats.insert("maxDensity".into(), json!(max));
    // Integral of the surface (≈ number of points, less what falls outside the grid or mask).
    stats.insert("integral".into(), json!(total));
    if mask.is_some() {
        stats.insert("maskedCells".into(), json!(masked));
    }
    Ok(RunOutput {
        kind: "raster".into(),
        path,
        layer: String::new(),
        feature_count: 0,
        geometry_type: "None".into(),
        fields: vec![],
        crs: w.def.clone(),
        working_crs: w.def.clone(),
        digest: hex::encode(hasher.finalize()),
        stats,
        warnings: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernels_integrate_to_one() {
        for k in [Kernel::Quartic, Kernel::Gaussian] {
            let (h, c) = (100.0, 2.0);
            let mut s = 0.0;
            let n = (4.0 * h / c) as i64;
            for i in -n..n {
                for j in -n..n {
                    let (x, y) = ((i as f64 + 0.5) * c, (j as f64 + 0.5) * c);
                    s += kernel_value(k, h, x * x + y * y) * c * c;
                }
            }
            let want = if k == Kernel::Quartic { 1.0 } else { 1.0 - (-4.5f64).exp() };
            assert!((s - want).abs() < 2e-3, "{k:?}: {s}");
        }
    }
}
