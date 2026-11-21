//! Terrain and hydrology (Phase 5, decision 0020).
//!
//! Surface tools (slope, aspect, hillshade) and hydrology work on a **projected, metric grid**.
//! A DEM in a geographic CRS is first resampled onto the UTM grid of its centre, with the method
//! the user chose (`options.resampling`). Neighbourhood tools read each strip with a one-row halo
//! above and below, so values at strip boundaries equal those of an unsplit computation (no
//! seams). Vertical units come from the band unit or the data set; when unknown the run asks
//! for `options.verticalUnits`, because metres and feet give different slopes.

pub mod contour;
pub mod hydro;
pub mod surface;

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::raster::{Grid, OnGrid, R, Raster, Resampling, warp};
use crate::analysis::{JobError, LayerFile, Options, io::err};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VerticalUnits {
    /// Metres.
    M,
    /// International feet (0.3048 m).
    Ft,
    /// US survey feet (1200/3937 m).
    UsFt,
}

impl VerticalUnits {
    pub fn metres(self) -> f64 {
        match self {
            VerticalUnits::M => 1.0,
            VerticalUnits::Ft => 0.3048,
            VerticalUnits::UsFt => 1200.0 / 3937.0,
        }
    }
    pub fn parse(unit: &str) -> Option<Self> {
        match unit.trim().to_ascii_lowercase().as_str() {
            "m" | "metre" | "metres" | "meter" | "meters" => Some(VerticalUnits::M),
            "ft" | "foot" | "feet" | "international foot" => Some(VerticalUnits::Ft),
            "us survey foot" | "us-ft" | "ftus" | "survey foot" => Some(VerticalUnits::UsFt),
            _ => None,
        }
    }
    pub const CHOICES: [(&'static str, &'static str); 3] =
        [("m", "Metres"), ("ft", "Feet (international)"), ("usFt", "US survey feet")];
}

/// A DEM ready for metric work: the source raster, possibly resampled onto a UTM grid.
pub struct Dem {
    /// The raster to read (the source itself, or the resampled copy in scratch).
    pub raster: Raster,
    /// Metres per vertical unit.
    pub z_to_m: f64,
    pub units: VerticalUnits,
    /// The resampling applied when the source was geographic.
    pub resampled: Option<(String, Resampling)>,
}

impl Dem {
    pub fn grid(&self) -> &Grid {
        &self.raster.grid
    }
    pub fn on_grid(&self, scratch: &Path) -> R<OnGrid<'_>> {
        OnGrid::new(&self.raster, &self.raster.grid, None, false, scratch, "options.resampling")
    }
}

fn metric_projected(crs: &str) -> bool {
    gdal::spatial_ref::SpatialRef::from_definition(crs)
        .map(|s| s.is_projected() && (s.linear_units() - 1.0).abs() < 1e-9)
        .unwrap_or(false)
}

/// Open a DEM for terrain work: vertical units known (or asked), projected metric grid (or
/// resampled with the chosen method), cut to `options.aoi` grown by `margin_cells`.
pub fn open_dem(file: &LayerFile, o: &Options, margin_cells: usize, scratch: &Path) -> R<Dem> {
    let src = Raster::open(file)?;
    if src.bands.len() != 1 {
        return Err(JobError::new(
            "invalid_input",
            format!("{} has {} bands; a DEM has one", src.label, src.bands.len()),
        ));
    }
    let units = match o.vertical_units.or_else(|| VerticalUnits::parse(&src.bands[0].unit)) {
        Some(u) => u,
        None => {
            return Err(JobError::choice(
                "options.verticalUnits",
                format!("the vertical units of {} are not recorded; choose them", src.label),
                &VerticalUnits::CHOICES,
            ));
        }
    };
    let aoi_window = |g: &Grid| -> R<Grid> {
        let Some(a) = o.aoi else { return Ok(g.clone()) };
        let b = crate::crs::Transformer::new("EPSG:4326", &g.crs, Some(a))
            .and_then(|t| t.bbox(a))
            .map_err(err)?;
        let (rx, ry) = (g.gt[1], g.gt[5].abs());
        let grown = [
            b[0] - rx * margin_cells as f64,
            b[1] - ry * margin_cells as f64,
            b[2] + rx * margin_cells as f64,
            b[3] + ry * margin_cells as f64,
        ];
        super::raster::ops::window_for(g, grown)
            .ok_or_else(|| JobError::new("invalid_input", "the chosen area does not overlap the DEM"))
    };
    if metric_projected(&src.grid.crs) {
        let win = aoi_window(&src.grid)?;
        if win == src.grid {
            return Ok(Dem { raster: src, z_to_m: units.metres(), units, resampled: None });
        }
        // Copy the window so the rest of the run reads a self-contained grid.
        std::fs::create_dir_all(scratch).map_err(err)?;
        let path = scratch.join(format!("dem-{}.tif", ulid::Ulid::generate()));
        let col0 = ((win.gt[0] - src.grid.gt[0]) / src.grid.gt[1]).round() as i64;
        let row0 = ((win.gt[3] - src.grid.gt[3]) / src.grid.gt[5]).round() as i64;
        let args = [
            "-srcwin".to_string(),
            col0.to_string(),
            row0.to_string(),
            win.width.to_string(),
            win.height.to_string(),
        ];
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        crate::import::translate(&src.ds, &path, &a).map_err(err)?;
        let raster = Raster::open(&LayerFile { path, layer: "raster".into(), label: src.label.clone() })?;
        return Ok(Dem { raster, z_to_m: units.metres(), units, resampled: None });
    }
    // Geographic (or non-metric) DEM: resample onto the UTM zone of its centre.
    let method = o.resampling.ok_or_else(|| {
        JobError::choice(
            "options.resampling",
            format!(
                "{} is not on a metric projected grid; terrain work resamples it to UTM. Choose how",
                src.label
            ),
            &[
                ("bilinear", "Bilinear (smooth surfaces)"),
                ("cubic", "Cubic (sharper)"),
                ("nearest", "Nearest (keeps values)"),
            ],
        )
    })?;
    let ext = src.grid.extent();
    let wgs = crate::crs::Transformer::new(&src.grid.crs, "EPSG:4326", None)
        .and_then(|t| t.bbox(ext))
        .map_err(err)?;
    let mut area = wgs;
    if let Some(a) = o.aoi {
        area = [a[0].max(wgs[0]), a[1].max(wgs[1]), a[2].min(wgs[2]), a[3].min(wgs[3])];
        if area[0] >= area[2] || area[1] >= area[3] {
            return Err(JobError::new("invalid_input", "the chosen area does not overlap the DEM"));
        }
    }
    let w = super::io::working_crs(&[Some(area)])?;
    // Native spacing in metres (along the centre latitude), rounded to a centimetre.
    let lat = ((area[1] + area[3]) / 2.0).to_radians();
    let cell = ((src.grid.gt[1].abs() * 111_320.0 * lat.cos()).min(src.grid.gt[5].abs() * 110_574.0) * 100.0)
        .round()
        / 100.0;
    let mut b = crate::crs::Transformer::new("EPSG:4326", &w.def, Some(area))
        .and_then(|t| t.bbox(area))
        .map_err(err)?;
    if o.aoi.is_some() {
        let m = cell * margin_cells as f64;
        b = [b[0] - m, b[1] - m, b[2] + m, b[3] + m];
    }
    let (x0, y1) = ((b[0] / cell).floor() * cell, (b[3] / cell).ceil() * cell);
    let (x1, y0) = ((b[2] / cell).ceil() * cell, (b[1] / cell).floor() * cell);
    let target = Grid {
        crs: w.def.clone(),
        gt: [x0, cell, 0.0, y1, 0.0, -cell],
        width: ((x1 - x0) / cell).round() as usize,
        height: ((y1 - y0) / cell).round() as usize,
    };
    std::fs::create_dir_all(scratch).map_err(err)?;
    let path = scratch.join(format!("dem-{}.tif", ulid::Ulid::generate()));
    let mut args = vec![
        "-of".to_string(),
        "GTiff".into(),
        "-ot".into(),
        "Float32".into(),
        "-dstnodata".into(),
        "-9999".into(),
    ];
    args.extend(super::raster::grid_args(&target, method));
    drop(warp(&[&src.ds], &path, &args)?);
    let raster = Raster::open(&LayerFile { path, layer: "raster".into(), label: src.label.clone() })?;
    Ok(Dem { raster, z_to_m: units.metres(), units, resampled: Some((w.def, method)) })
}

/// Rows `[row0 - 1, row0 + rows + 1)` of the DEM in metres (NaN outside the grid or NoData),
/// so 3 × 3 kernels can be evaluated for every row of the strip.
pub fn strip_with_halo(on: &OnGrid, dem: &Dem, row0: usize, rows: usize) -> R<Vec<f64>> {
    let g = dem.grid();
    let w = g.width;
    let mut out = vec![f64::NAN; (rows + 2) * w];
    let top = row0.saturating_sub(1);
    let bottom = (row0 + rows + 1).min(g.height);
    let v = on.read(1, top, bottom - top, w, false)?;
    let offset = if row0 == 0 { 1 } else { 0 };
    for (i, x) in v.iter().enumerate() {
        out[offset * w + i] = x * dem.z_to_m;
    }
    Ok(out)
}
