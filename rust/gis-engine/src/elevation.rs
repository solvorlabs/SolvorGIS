//! Elevation samples from a DEM raster (bilinear between cell centres).

use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use crate::query::with_dataset;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElevationSample {
    pub lon: f64,
    pub lat: f64,
    /// Metres; None outside the DEM or on NoData.
    pub elevation_m: Option<f64>,
}

pub const MAX_POINTS: usize = 2_000;

/// Sample `points` ([lon, lat] in the DEM's geographic CRS, EPSG:4326 for Copernicus).
pub fn sample(dem: &Path, points: &[[f64; 2]]) -> Result<Vec<ElevationSample>> {
    anyhow::ensure!(points.len() <= MAX_POINTS, "at most {MAX_POINTS} points per request");
    with_dataset(dem, |ds| {
        let gt = ds.geo_transform()?;
        let (w, h) = ds.raster_size();
        let band = ds.rasterband(1)?;
        let nodata = band.no_data_value();
        let mut out = Vec::with_capacity(points.len());
        for &[lon, lat] in points {
            // Continuous pixel coordinates relative to cell centres.
            let px = (lon - gt[0]) / gt[1] - 0.5;
            let py = (lat - gt[3]) / gt[5] - 0.5;
            let value = if !px.is_finite()
                || !py.is_finite()
                || px < -0.5
                || py < -0.5
                || px > w as f64 - 0.5
                || py > h as f64 - 0.5
            {
                None
            } else {
                let x0 = px.floor().clamp(0.0, (w - 1) as f64) as isize;
                let y0 = py.floor().clamp(0.0, (h - 1) as f64) as isize;
                let x1 = (x0 + 1).min(w as isize - 1);
                let y1 = (y0 + 1).min(h as isize - 1);
                let buf = band.read_as::<f64>((x0, y0), (2.min(w), 2.min(h)), (2.min(w), 2.min(h)), None);
                match buf {
                    Ok(b) => {
                        let d = b.data();
                        let at = |dx: isize, dy: isize| -> Option<f64> {
                            let ix = if x0 + dx > x1 { 0 } else { dx } as usize;
                            let iy = if y0 + dy > y1 { 0 } else { dy } as usize;
                            let v = *d.get(iy * 2.min(w) + ix)?;
                            if Some(v) == nodata || !v.is_finite() { None } else { Some(v) }
                        };
                        let fx = (px - x0 as f64).clamp(0.0, 1.0);
                        let fy = (py - y0 as f64).clamp(0.0, 1.0);
                        match (at(0, 0), at(1, 0), at(0, 1), at(1, 1)) {
                            (Some(a), Some(b), Some(c), Some(e)) => {
                                Some((a * (1.0 - fx) + b * fx) * (1.0 - fy) + (c * (1.0 - fx) + e * fx) * fy)
                            }
                            (Some(a), ..) => Some(a),
                            _ => None,
                        }
                    }
                    Err(_) => None,
                }
            };
            out.push(ElevationSample { lon, lat, elevation_m: value.map(|v| (v * 100.0).round() / 100.0) });
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdal::{DriverManager, raster::Buffer};

    #[test]
    fn bilinear_sample_on_a_plane_is_exact() {
        // z = 10*col + 100*row on a 0.001° grid: bilinear interpolation reproduces planes exactly.
        let path = std::env::temp_dir().join(format!("solvor-dem-{}.tif", std::process::id()));
        {
            let drv = DriverManager::get_driver_by_name("GTiff").unwrap();
            let mut ds = drv.create_with_band_type::<f64, _>(&path, 4, 4, 1).unwrap();
            ds.set_geo_transform(&[4.0, 0.001, 0.0, 52.004, 0.0, -0.001]).unwrap();
            ds.set_spatial_ref(&gdal::spatial_ref::SpatialRef::from_epsg(4326).unwrap()).unwrap();
            let data: Vec<f64> = (0..16).map(|i| 10.0 * (i % 4) as f64 + 100.0 * (i / 4) as f64).collect();
            let mut b = ds.rasterband(1).unwrap();
            b.write((0, 0), (4, 4), &mut Buffer::new((4, 4), data)).unwrap();
            b.set_no_data_value(Some(-9999.0)).unwrap();
        }
        // Centre of cell (1,1) is (4.0015, 52.0025) -> 110; halfway to (2,2) -> 165.
        let s = sample(&path, &[[4.0015, 52.0025], [4.002, 52.002], [5.0, 52.0]]).unwrap();
        assert_eq!(s[0].elevation_m, Some(110.0));
        assert_eq!(s[1].elevation_m, Some(165.0));
        assert_eq!(s[2].elevation_m, None);
        let _ = std::fs::remove_file(path);
    }
}
