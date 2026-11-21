//! Slope, aspect and hillshade with Horn's 3 × 3 gradient on a metric grid.
//!
//! For neighbours `a b c / d e f / g h i` (north row first) and cell sizes `dx`, `dy` in metres:
//! `∂z/∂x = ((c + 2f + i) − (a + 2d + g)) / 8dx` (east positive) and
//! `∂z/∂y = ((a + 2b + c) − (g + 2h + i)) / 8dy` (north positive).
//! - **Slope**: `atan(|∇z|)` in degrees, or `100 · |∇z|` in percent.
//! - **Aspect**: the compass direction the slope faces (downslope), 0–360° clockwise from north.
//!   A flat cell (zero gradient) has aspect **−1**.
//! - **Hillshade**: `255 · max(0, n · L)` with `n` the surface normal and `L` the sun direction
//!   from `azimuth` (clockwise from north) and `altitude` above the horizon; `zFactor`
//!   exaggerates relief for display.
//!
//! A cell on the edge of the DEM, or with a NoData neighbour, is NoData. Strips are read with a
//! one-row halo, so results do not depend on where the processing windows split the grid.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, json};

use super::{open_dem, strip_with_halo};
use crate::analysis::{
    Ctx, LayerFile, Options, RunOutput,
    raster::{OutType, R, RasterWriter, strips},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SlopeUnits {
    #[default]
    Degrees,
    Percent,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Surface {
    Slope(SlopeUnits),
    Aspect,
    Hillshade { azimuth: f64, altitude: f64, z_factor: f64 },
}

/// Gradient (east, north) at the centre of a 3 × 3 window; None with a NoData neighbour.
pub fn horn(w: [f64; 9], dx: f64, dy: f64) -> Option<(f64, f64)> {
    if w.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let [a, b, c, d, _e, f, g, h, i] = w;
    let gx = ((c + 2.0 * f + i) - (a + 2.0 * d + g)) / (8.0 * dx);
    let gy = ((a + 2.0 * b + c) - (g + 2.0 * h + i)) / (8.0 * dy);
    Some((gx, gy))
}

pub fn value(kind: Surface, gx: f64, gy: f64) -> f64 {
    match kind {
        Surface::Slope(SlopeUnits::Degrees) => gx.hypot(gy).atan().to_degrees(),
        Surface::Slope(SlopeUnits::Percent) => 100.0 * gx.hypot(gy),
        Surface::Aspect => {
            if gx == 0.0 && gy == 0.0 {
                -1.0
            } else {
                (-gx).atan2(-gy).to_degrees().rem_euclid(360.0)
            }
        }
        Surface::Hillshade { azimuth, altitude, z_factor } => {
            let (gx, gy) = (gx * z_factor, gy * z_factor);
            let (az, alt) = (azimuth.to_radians(), altitude.to_radians());
            let l = (az.sin() * alt.cos(), az.cos() * alt.cos(), alt.sin());
            let cos_i = (-gx * l.0 - gy * l.1 + l.2) / (1.0 + gx * gx + gy * gy).sqrt();
            255.0 * cos_i.max(0.0)
        }
    }
}

pub fn surface(input: &LayerFile, kind: Surface, o: &Options, out: &Path, ctx: &mut Ctx) -> R<RunOutput> {
    let scratch = ctx.scratch.clone();
    let dem = open_dem(input, o, 1, &scratch)?;
    let g = dem.grid().clone();
    let (dx, dy) = (g.gt[1].abs(), g.gt[5].abs());
    let on = dem.on_grid(&scratch)?;
    let (name, unit) = match kind {
        Surface::Slope(SlopeUnits::Degrees) => ("slope", "°"),
        Surface::Slope(SlopeUnits::Percent) => ("slope", "%"),
        Surface::Aspect => ("aspect", "° from north"),
        Surface::Hillshade { .. } => ("hillshade", "0–255"),
    };
    let mut w = RasterWriter::create(out, &g, &[name.to_string()], OutType::Float)?;
    let (mut flat, mut edge) = (0u64, 0u64);
    let width = g.width;
    for (row0, rows) in strips(&g, ctx, &format!("computing {name}")) {
        let z = strip_with_halo(&on, &dem, row0, rows)?;
        let mut v = vec![f64::NAN; rows * width];
        for r in 0..rows {
            for c in 0..width {
                if c == 0 || c + 1 == width {
                    edge += 1;
                    continue;
                }
                let at = |rr: usize, cc: usize| z[rr * width + cc];
                let win = [
                    at(r, c - 1),
                    at(r, c),
                    at(r, c + 1),
                    at(r + 1, c - 1),
                    at(r + 1, c),
                    at(r + 1, c + 1),
                    at(r + 2, c - 1),
                    at(r + 2, c),
                    at(r + 2, c + 1),
                ];
                if let Some((gx, gy)) = horn(win, dx, dy) {
                    if gx == 0.0 && gy == 0.0 {
                        flat += 1;
                    }
                    v[r * width + c] = value(kind, gx, gy);
                }
            }
        }
        w.write(1, row0, rows, &v)?;
        ctx.step((row0 + rows) as u64)?;
    }
    w.band_meta(1, 1.0, 0.0, unit)?;
    let mut stats = Map::new();
    stats.insert("method".into(), json!("Horn 3 × 3"));
    stats.insert("unit".into(), json!(unit));
    stats.insert("cellSizeM".into(), json!([dx, dy]));
    stats.insert("verticalUnits".into(), json!(dem.units));
    stats.insert("flatCells".into(), json!(flat));
    stats.insert("edgeCells".into(), json!(edge));
    if let Some((crs, m)) = &dem.resampled {
        stats.insert("resampledTo".into(), json!({"crs": crs, "method": m}));
    }
    if let Surface::Hillshade { azimuth, altitude, z_factor } = kind {
        stats.insert("sun".into(), json!({"azimuth": azimuth, "altitude": altitude, "zFactor": z_factor}));
    }
    if kind == Surface::Aspect {
        stats.insert("flatAspect".into(), json!(-1));
    }
    w.finish(stats, vec![])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// z = 2x + 1y on a 10 m grid: gradient (2, 1) everywhere.
    fn plane() -> [f64; 9] {
        let z = |x: f64, y: f64| 2.0 * x + y;
        let mut w = [0.0; 9];
        for (k, (dyi, dxi)) in
            [(1, -1), (1, 0), (1, 1), (0, -1), (0, 0), (0, 1), (-1, -1), (-1, 0), (-1, 1)].iter().enumerate()
        {
            w[k] = z(*dxi as f64 * 10.0, *dyi as f64 * 10.0);
        }
        w
    }

    #[test]
    fn plane_slope_aspect_hillshade() {
        let (gx, gy) = horn(plane(), 10.0, 10.0).unwrap();
        assert!((gx - 2.0).abs() < 1e-12 && (gy - 1.0).abs() < 1e-12);
        let s = value(Surface::Slope(SlopeUnits::Degrees), gx, gy);
        assert!((s - 5f64.sqrt().atan().to_degrees()).abs() < 1e-9);
        assert!((value(Surface::Slope(SlopeUnits::Percent), gx, gy) - 100.0 * 5f64.sqrt()).abs() < 1e-9);
        // Downslope is (−2, −1): mostly west, a little south → 243.43°.
        let a = value(Surface::Aspect, gx, gy);
        assert!((a - (180.0 + (2f64).atan().to_degrees())).abs() < 1e-9, "{a}");
        // Sun from the WSW-ish downslope direction, 45° up: n·L by hand.
        let h = value(Surface::Hillshade { azimuth: a, altitude: 45.0, z_factor: 1.0 }, gx, gy);
        let want =
            255.0 * ((5f64.sqrt() * 45f64.to_radians().cos() + 45f64.to_radians().sin()) / 6f64.sqrt());
        assert!((h - want).abs() < 1e-9, "{h} vs {want}");
        assert_eq!(value(Surface::Aspect, 0.0, 0.0), -1.0);
        let mut w = plane();
        w[3] = f64::NAN;
        assert!(horn(w, 10.0, 10.0).is_none());
    }
}
