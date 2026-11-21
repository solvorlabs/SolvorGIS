//! Georeferencing a scan from ground control points (GCPs).
//!
//! The model maps (pixel, line) to map (x, y) with a polynomial of order 1 (affine, at least
//! 3 points), 2 (at least 6) or 3 (at least 10). The order is chosen by the user from the
//! orders the point count allows; the default is affine. Fitting is least squares on
//! normalised coordinates. Before accepting a fit:
//! - too few points for the order fail with `insufficient_controls`;
//! - a design matrix with condition number above [`MAX_CONDITION`] (collinear or clustered
//!   points) fails with `ill_conditioned`;
//! - with no redundant point the residuals are zero by construction, so a warning says that
//!   the accuracy is unknown.
//!
//! Accuracy is reported as the RMSE of the residuals and as the leave-one-out RMSE (each point
//! predicted by a fit without it), in metres and in source pixels.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, json};

use super::{R, Raster, Resampling, ops::describe, warp};
use crate::analysis::{Ctx, JobError, LayerFile, RunOutput, io::err};

/// Largest accepted condition number of the normalised design matrix.
pub const MAX_CONDITION: f64 = 1.0e6;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gcp {
    #[serde(default)]
    pub id: Option<String>,
    /// Column in the scan (0 = left edge of the first pixel).
    pub pixel: f64,
    /// Row in the scan (0 = top edge of the first row).
    pub line: f64,
    /// Map coordinates in `gcpCrs`.
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Residual {
    pub id: String,
    pub dx: f64,
    pub dy: f64,
    pub error_m: f64,
    pub error_px: f64,
    /// Error when this point is left out of the fit (none without redundancy).
    pub loo_m: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fit {
    pub order: u8,
    pub points: usize,
    /// Points beyond the minimum for the order.
    pub redundancy: usize,
    pub allowed_orders: Vec<u8>,
    pub condition: f64,
    pub residuals: Vec<Residual>,
    pub rmse_m: f64,
    pub rmse_px: f64,
    pub loo_rmse_m: Option<f64>,
    /// Approximate map size of one source pixel (metres).
    pub pixel_size_m: f64,
    pub warnings: Vec<String>,
}

pub fn min_points(order: u8) -> usize {
    match order {
        1 => 3,
        2 => 6,
        _ => 10,
    }
}

fn terms(order: u8, u: f64, v: f64) -> Vec<f64> {
    let mut t = vec![1.0, u, v];
    if order >= 2 {
        t.extend([u * u, u * v, v * v]);
    }
    if order >= 3 {
        t.extend([u * u * u, u * u * v, u * v * v, v * v * v]);
    }
    t
}

/// Solve the symmetric positive system `m · x = b` (Gaussian elimination, partial pivoting).
fn solve(mut m: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for c in 0..n {
        let p = (c..n).max_by(|&i, &j| m[i][c].abs().total_cmp(&m[j][c].abs()))?;
        if m[p][c].abs() < 1e-300 {
            return None;
        }
        m.swap(c, p);
        b.swap(c, p);
        for r in c + 1..n {
            let f = m[r][c] / m[c][c];
            for k in c..n {
                m[r][k] -= f * m[c][k];
            }
            b[r] -= f * b[c];
        }
    }
    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        let s: f64 = (r + 1..n).map(|k| m[r][k] * x[k]).sum();
        x[r] = (b[r] - s) / m[r][r];
    }
    Some(x)
}

/// Eigenvalues of a symmetric matrix (cyclic Jacobi).
fn eigenvalues(mut a: Vec<Vec<f64>>) -> Vec<f64> {
    let n = a.len();
    for _ in 0..100 {
        let off: f64 = (0..n)
            .flat_map(|i| (0..n).filter(move |j| *j != i).map(move |j| (i, j)))
            .map(|(i, j)| a[i][j] * a[i][j])
            .sum();
        if off < 1e-30 {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                if a[p][q].abs() < 1e-300 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let t = if theta == 0.0 { 1.0 } else { t };
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in a.iter_mut() {
                    let (akp, akq) = (row[p], row[q]);
                    row[p] = c * akp - s * akq;
                    row[q] = s * akp + c * akq;
                }
                for k in 0..n {
                    let (apk, aqk) = (a[p][k], a[q][k]);
                    a[p][k] = c * apk - s * aqk;
                    a[q][k] = s * apk + c * aqk;
                }
            }
        }
    }
    (0..n).map(|i| a[i][i]).collect()
}

/// A fitted polynomial on normalised pixel coordinates.
struct Model {
    order: u8,
    centre: (f64, f64),
    scale: f64,
    cx: Vec<f64>,
    cy: Vec<f64>,
    condition: f64,
}

impl Model {
    fn eval(&self, pixel: f64, line: f64) -> (f64, f64) {
        let t = terms(self.order, (pixel - self.centre.0) / self.scale, (line - self.centre.1) / self.scale);
        let dot = |c: &[f64]| t.iter().zip(c).map(|(a, b)| a * b).sum::<f64>();
        (dot(&self.cx), dot(&self.cy))
    }
}

fn fit_model(g: &[&Gcp], order: u8) -> R<Model> {
    let n = g.len();
    let m = terms(order, 0.0, 0.0).len();
    let centre =
        (g.iter().map(|p| p.pixel).sum::<f64>() / n as f64, g.iter().map(|p| p.line).sum::<f64>() / n as f64);
    let scale = g
        .iter()
        .map(|p| (p.pixel - centre.0).abs().max((p.line - centre.1).abs()))
        .fold(0.0, f64::max)
        .max(1e-9);
    let rows: Vec<Vec<f64>> =
        g.iter().map(|p| terms(order, (p.pixel - centre.0) / scale, (p.line - centre.1) / scale)).collect();
    let mut ata = vec![vec![0.0; m]; m];
    let (mut atx, mut aty) = (vec![0.0; m], vec![0.0; m]);
    for (r, p) in rows.iter().zip(g) {
        for i in 0..m {
            for j in 0..m {
                ata[i][j] += r[i] * r[j];
            }
            atx[i] += r[i] * p.x;
            aty[i] += r[i] * p.y;
        }
    }
    let ev = eigenvalues(ata.clone());
    let (lo, hi) = ev.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), e| (lo.min(e.abs()), hi.max(e.abs())));
    let condition = if lo <= hi * 1e-24 { f64::INFINITY } else { (hi / lo).sqrt() };
    if !condition.is_finite() || condition > MAX_CONDITION {
        return Err(JobError::new(
            "ill_conditioned",
            format!(
                "the control points are collinear or too clustered for an order-{order} model (condition number {})",
                if condition.is_finite() { format!("{condition:.3e}") } else { "infinite".into() }
            ),
        )
        .action("Spread the control points over the whole scan, not along one line, or use a lower order."));
    }
    let cx = solve(ata.clone(), atx)
        .ok_or_else(|| JobError::new("ill_conditioned", "the control points do not determine a model"))?;
    let cy = solve(ata, aty)
        .ok_or_else(|| JobError::new("ill_conditioned", "the control points do not determine a model"))?;
    Ok(Model { order, centre, scale, cx, cy, condition })
}

/// Metres per unit of the GCP CRS in x and y at a latitude (geographic CRS) or 1 (projected).
fn metres(geographic: bool, lat: f64) -> (f64, f64) {
    if geographic { (111_320.0 * lat.to_radians().cos(), 110_574.0) } else { (1.0, 1.0) }
}

pub fn fit(gcps: &[Gcp], order: Option<u8>, gcp_crs: &str) -> R<Fit> {
    let srs = gdal::spatial_ref::SpatialRef::from_definition(gcp_crs).map_err(|_| {
        JobError::new("invalid_crs", format!("'{gcp_crs}' is not a coordinate reference system"))
    })?;
    let geographic = srs.is_geographic();
    if gcps.iter().any(|g| ![g.pixel, g.line, g.x, g.y].iter().all(|v| v.is_finite())) {
        return Err(JobError::new("invalid_input", "every control point needs pixel, line, x and y numbers"));
    }
    let n = gcps.len();
    let allowed: Vec<u8> = [1u8, 2, 3].into_iter().filter(|o| n >= min_points(*o)).collect();
    let order = order.unwrap_or(1);
    if !(1..=3).contains(&order) {
        return Err(JobError::new("invalid_input", "the model order must be 1, 2 or 3"));
    }
    if n < min_points(order) {
        return Err(JobError::new(
            "insufficient_controls",
            format!("an order-{order} model needs at least {} control points; {n} given", min_points(order)),
        )
        .action(if n >= 3 {
            "Add control points or choose a lower order."
        } else {
            "Add control points (at least 3 for an affine fit)."
        }));
    }
    let all: Vec<&Gcp> = gcps.iter().collect();
    let model = fit_model(&all, order)?;
    let lat = gcps.iter().map(|g| g.y).sum::<f64>() / n as f64;
    let (mx, my) = metres(geographic, lat);
    // Pixel size from the model's Jacobian at the centre.
    let (x0, y0) = model.eval(model.centre.0, model.centre.1);
    let (x1, y1) = model.eval(model.centre.0 + 1.0, model.centre.1);
    let (x2, y2) = model.eval(model.centre.0, model.centre.1 + 1.0);
    let det = ((x1 - x0) * mx * (y2 - y0) * my - (x2 - x0) * mx * (y1 - y0) * my).abs();
    let pixel_size_m = det.sqrt().max(1e-12);
    let redundancy = n - min_points(order);
    let mut residuals = Vec::new();
    let mut loo_sq = 0.0;
    for (i, g) in gcps.iter().enumerate() {
        let (px, py) = model.eval(g.pixel, g.line);
        let (dx, dy) = (px - g.x, py - g.y);
        let error_m = ((dx * mx).powi(2) + (dy * my).powi(2)).sqrt();
        let loo_m = if redundancy > 0 {
            let others: Vec<&Gcp> =
                gcps.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, g)| g).collect();
            fit_model(&others, order).ok().map(|m| {
                let (qx, qy) = m.eval(g.pixel, g.line);
                (((qx - g.x) * mx).powi(2) + ((qy - g.y) * my).powi(2)).sqrt()
            })
        } else {
            None
        };
        if let Some(l) = loo_m {
            loo_sq += l * l;
        }
        residuals.push(Residual {
            id: g.id.clone().unwrap_or_else(|| (i + 1).to_string()),
            dx,
            dy,
            error_m,
            error_px: error_m / pixel_size_m,
            loo_m,
        });
    }
    let rmse_m = (residuals.iter().map(|r| r.error_m * r.error_m).sum::<f64>() / n as f64).sqrt();
    let mut warnings = Vec::new();
    if redundancy == 0 {
        warnings.push(format!(
            "{n} points is the minimum for an order-{order} model: residuals are zero by construction and the accuracy is unknown; add points to measure it"
        ));
    }
    if let Some(worst) = residuals.iter().max_by(|a, b| a.error_m.total_cmp(&b.error_m))
        && redundancy > 0
        && worst.error_m > 3.0 * rmse_m.max(1e-9)
        && n >= 5
    {
        warnings.push(format!(
            "point {} has a residual of {:.1} m, over three times the RMSE; check it",
            worst.id, worst.error_m
        ));
    }
    Ok(Fit {
        order,
        points: n,
        redundancy,
        allowed_orders: allowed,
        condition: model.condition,
        rmse_px: rmse_m / pixel_size_m,
        rmse_m,
        loo_rmse_m: (redundancy > 0).then(|| (loo_sq / n as f64).sqrt()),
        residuals,
        pixel_size_m,
        warnings,
    })
}

/// Warp the scan with the fitted model into `gcp_crs` (or `target_crs`).
#[allow(clippy::too_many_arguments)]
pub fn georeference(
    input: &LayerFile,
    gcps: &[Gcp],
    gcp_crs: &str,
    order: Option<u8>,
    method: Option<Resampling>,
    target_crs: Option<&str>,
    max_size: Option<usize>,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let f = fit(gcps, order, gcp_crs)?;
    let method = method.unwrap_or(Resampling::Bilinear);
    let ds = gdal::Dataset::open(&input.path).map_err(err)?;
    let (w, h) = ds.raster_size();
    std::fs::create_dir_all(out).map_err(err)?;
    ctx.stage("georeferencing", None);
    let vrt = ctx.scratch.join(format!("gcps-{}.vrt", ulid::Ulid::generate()));
    std::fs::create_dir_all(&ctx.scratch).map_err(err)?;
    let mut targs: Vec<String> = vec!["-of".into(), "VRT".into(), "-a_srs".into(), gcp_crs.into()];
    for g in gcps {
        targs.extend([
            "-gcp".into(),
            g.pixel.to_string(),
            g.line.to_string(),
            g.x.to_string(),
            g.y.to_string(),
        ]);
    }
    let ta: Vec<&str> = targs.iter().map(String::as_str).collect();
    crate::import::translate(&ds, &vrt, &ta).map_err(err)?;
    drop(ds);
    let src = gdal::Dataset::open(&vrt).map_err(err)?;
    let path = out.join("result.tif");
    let _ = std::fs::remove_file(&path);
    let mut args: Vec<String> =
        ["-of", "GTiff", "-co", "TILED=YES", "-co", "COMPRESS=DEFLATE", "-q", "-order"]
            .map(String::from)
            .to_vec();
    args.push(f.order.to_string());
    args.extend(["-r".into(), method.gdal().into(), "-t_srs".into(), target_crs.unwrap_or(gcp_crs).into()]);
    args.extend(["-dstalpha".into()]);
    if let Some(m) = max_size
        && w.max(h) > m
    {
        if w >= h {
            args.extend(["-ts".into(), m.to_string(), "0".into()]);
        } else {
            args.extend(["-ts".into(), "0".into(), m.to_string()]);
        }
    }
    drop(warp(&[&src], &path, &args)?);
    ctx.check()?;
    let raster = Raster::open(&LayerFile {
        path: path.clone(),
        layer: "raster".into(),
        label: "georeferenced".into(),
    })?;
    let mut stats = Map::new();
    stats.insert("fit".into(), json!(f));
    stats.insert("preview".into(), json!(max_size.is_some_and(|m| w.max(h) > m)));
    stats.insert("method".into(), json!(method));
    stats.insert("sourceSize".into(), json!([w, h]));
    let warnings = f.warnings.clone();
    drop(raster);
    describe(&path, stats, warnings, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gcp(p: f64, l: f64, x: f64, y: f64) -> Gcp {
        Gcp { id: None, pixel: p, line: l, x, y }
    }

    #[test]
    fn recovers_an_affine_model() {
        // x = 100000 + 2 p + 0.1 l ; y = 450000 - 0.05 p - 2 l
        let t = |p: f64, l: f64| (100_000.0 + 2.0 * p + 0.1 * l, 450_000.0 - 0.05 * p - 2.0 * l);
        let pts: Vec<Gcp> = [(0.0, 0.0), (1000.0, 0.0), (0.0, 800.0), (1000.0, 800.0), (500.0, 400.0)]
            .iter()
            .map(|&(p, l)| {
                let (x, y) = t(p, l);
                gcp(p, l, x, y)
            })
            .collect();
        let f = fit(&pts, Some(1), "EPSG:28992").unwrap();
        assert!(f.rmse_m < 1e-6, "{}", f.rmse_m);
        assert_eq!(f.redundancy, 2);
        assert!((f.pixel_size_m - (4.0f64 - 0.005).sqrt()).abs() < 1e-6);
        assert_eq!(f.allowed_orders, vec![1]);
    }

    #[test]
    fn rejects_too_few_and_collinear_points() {
        let e = fit(&[gcp(0.0, 0.0, 0.0, 0.0), gcp(10.0, 0.0, 10.0, 0.0)], None, "EPSG:28992").unwrap_err();
        assert_eq!(e.code, "insufficient_controls");
        let line: Vec<Gcp> =
            (0..5).map(|i| gcp(i as f64 * 10.0, i as f64 * 10.0, i as f64, i as f64)).collect();
        assert_eq!(fit(&line, None, "EPSG:28992").unwrap_err().code, "ill_conditioned");
        let six: Vec<Gcp> = (0..6).map(|i| gcp(i as f64, (i * i) as f64, i as f64, 0.0)).collect();
        assert_eq!(fit(&six, Some(3), "EPSG:28992").unwrap_err().code, "insufficient_controls");
    }

    #[test]
    fn minimal_set_warns_and_noise_shows_in_residuals() {
        let three = [gcp(0.0, 0.0, 0.0, 0.0), gcp(100.0, 0.0, 100.0, 0.0), gcp(0.0, 100.0, 0.0, -100.0)];
        let f = fit(&three, None, "EPSG:28992").unwrap();
        assert!(f.warnings[0].contains("accuracy is unknown"));
        assert!(f.loo_rmse_m.is_none());
        let mut noisy = three.to_vec();
        noisy.push(gcp(100.0, 100.0, 103.0, -100.0));
        let f = fit(&noisy, None, "EPSG:28992").unwrap();
        // One 3 m error spread over four points by least squares: every residual is 0.75 m.
        assert!((f.rmse_m - 0.75).abs() < 1e-9, "{}", f.rmse_m);
        assert!(f.loo_rmse_m.unwrap() > f.rmse_m);
    }
}
