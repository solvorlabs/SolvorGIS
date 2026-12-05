//! Raster and Earth-observation analysis (decision 0019).
//!
//! Every raster tool runs on one explicit **target grid** (CRS, geotransform, size). Inputs on
//! that grid are read directly in windows; inputs on another grid are resampled onto it through
//! a GDAL warped VRT with the resampling method the user chose (`options.resampling`). Class and
//! quality bands (SCL, QA_PIXEL) are always resampled with nearest neighbour. The engine never
//! picks a resampling method silently: misaligned inputs without a method stop the run with a
//! `choice_required` error.
//!
//! Values are processed as `f64` in strips of [`STRIP_ROWS`] rows: stored values are turned
//! into physical values with each band's scale and offset, and NoData becomes NaN. Results are
//! written strip by strip to a tiled GeoTIFF (Float32, NoData −9999 unless the tool keeps the
//! source type) and become a Cloud-Optimised GeoTIFF when registered. The digest covers the
//! grid and the pixel values, so the same inputs give the same digest on every target.

pub mod calc;
pub mod georef;
pub mod ops;
pub mod sensor;
pub mod series;
pub mod zonal;

use std::{
    ffi::CString,
    path::{Path, PathBuf},
    ptr,
};

use gdal::{
    Dataset, DriverManager, Metadata,
    raster::{Buffer, GdalDataType, RasterCreationOptions},
    spatial_ref::SpatialRef,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{Ctx, JobError, LayerFile, RunOutput, io::err};
use crate::crs;

pub type R<T> = Result<T, JobError>;

/// Rows per processing strip.
pub const STRIP_ROWS: usize = 256;
/// NoData of Float32 results.
pub const NODATA: f64 = -9999.0;
/// Largest grid a tool accepts (cells).
pub const MAX_CELLS: u64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Resampling {
    Nearest,
    Bilinear,
    Cubic,
    Average,
    Mode,
}

impl Resampling {
    pub fn gdal(self) -> &'static str {
        match self {
            Resampling::Nearest => "near",
            Resampling::Bilinear => "bilinear",
            Resampling::Cubic => "cubic",
            Resampling::Average => "average",
            Resampling::Mode => "mode",
        }
    }
    pub const CHOICES: [(&'static str, &'static str); 5] = [
        ("nearest", "Nearest neighbour (keeps original values; classes)"),
        ("bilinear", "Bilinear (smooth continuous values)"),
        ("cubic", "Cubic (sharper continuous values)"),
        ("average", "Average (when making cells larger)"),
        ("mode", "Most common value (classes, when making cells larger)"),
    ];
}

/// A raster grid: CRS definition, north-up geotransform and size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grid {
    pub crs: String,
    pub gt: [f64; 6],
    pub width: usize,
    pub height: usize,
}

impl Grid {
    pub fn of(ds: &Dataset, label: &str) -> R<Self> {
        let gt = ds.geo_transform().map_err(|_| {
            JobError::new("invalid_crs", format!("{label} has no georeferencing"))
                .action("Georeference the raster first (Imagery → Georeference).")
        })?;
        if gt[2] != 0.0 || gt[4] != 0.0 {
            return Err(JobError::new(
                "invalid_input",
                format!("{label} is rotated; warp it north-up first"),
            ));
        }
        let srs = ds.spatial_ref().map_err(|_| {
            JobError::new("invalid_crs", format!("{label} has no coordinate reference system"))
                .action("Re-import the raster with a CRS.")
        })?;
        let info = crs::identify(&srs);
        let crs = info.epsg.map(|e| format!("EPSG:{e}")).unwrap_or(info.wkt);
        let (width, height) = ds.raster_size();
        Ok(Self { crs, gt, width, height })
    }
    pub fn res(&self) -> (f64, f64) {
        (self.gt[1], self.gt[5])
    }
    /// [minx, miny, maxx, maxy] in the grid CRS.
    pub fn extent(&self) -> [f64; 4] {
        let x1 = self.gt[0] + self.gt[1] * self.width as f64;
        let y1 = self.gt[3] + self.gt[5] * self.height as f64;
        [self.gt[0].min(x1), self.gt[3].min(y1), self.gt[0].max(x1), self.gt[3].max(y1)]
    }
    pub fn cells(&self) -> u64 {
        self.width as u64 * self.height as u64
    }
    /// Same CRS and pixel size, and the origins differ by whole pixels: the integer offset of
    /// this grid's (0, 0) in `other`'s pixel space.
    pub fn offset_in(&self, other: &Grid) -> Option<(isize, isize)> {
        if !same_crs(&self.crs, &other.crs) {
            return None;
        }
        let tol = 1e-6 * self.gt[1].abs().max(1e-12);
        if (self.gt[1] - other.gt[1]).abs() > tol || (self.gt[5] - other.gt[5]).abs() > tol {
            return None;
        }
        let dx = (self.gt[0] - other.gt[0]) / other.gt[1];
        let dy = (self.gt[3] - other.gt[3]) / other.gt[5];
        let (rx, ry) = (dx.round(), dy.round());
        ((dx - rx).abs() < 1e-6 && (dy - ry).abs() < 1e-6).then_some((rx as isize, ry as isize))
    }
    /// This grid cut to the window (col0, row0, w, h).
    pub fn window(&self, col0: isize, row0: isize, w: usize, h: usize) -> Grid {
        let mut gt = self.gt;
        gt[0] += col0 as f64 * gt[1];
        gt[3] += row0 as f64 * gt[5];
        Grid { crs: self.crs.clone(), gt, width: w, height: h }
    }
    /// Pixel (col, row) containing a point in the grid CRS.
    pub fn pixel(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        let c = ((x - self.gt[0]) / self.gt[1]).floor();
        let r = ((y - self.gt[3]) / self.gt[5]).floor();
        (c >= 0.0 && r >= 0.0 && (c as usize) < self.width && (r as usize) < self.height)
            .then_some((c as usize, r as usize))
    }
    pub fn to_json(&self) -> Value {
        json!({"crs": self.crs, "geoTransform": self.gt, "width": self.width, "height": self.height})
    }
}

pub fn same_crs(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (SpatialRef::from_definition(a), SpatialRef::from_definition(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// Metadata of one band.
#[derive(Debug, Clone, PartialEq)]
pub struct BandInfo {
    /// 1-based band index in the file.
    pub index: usize,
    pub name: String,
    pub scale: f64,
    pub offset: f64,
    pub nodata: Option<f64>,
    pub data_type: GdalDataType,
    pub unit: String,
}

/// An opened raster input.
pub struct Raster {
    pub label: String,
    pub path: PathBuf,
    pub ds: Dataset,
    pub grid: Grid,
    pub bands: Vec<BandInfo>,
}

impl Raster {
    pub fn open(file: &LayerFile) -> R<Self> {
        let ds = Dataset::open(&file.path).map_err(|e| {
            JobError::new("missing_resource", format!("{} could not be opened: {e}", file.label))
        })?;
        if ds.raster_count() == 0 {
            return Err(JobError::new("invalid_input", format!("{} is not a raster", file.label)));
        }
        let grid = Grid::of(&ds, &file.label)?;
        let mut bands = Vec::new();
        for i in 1..=ds.raster_count() {
            let b = ds.rasterband(i).map_err(err)?;
            bands.push(BandInfo {
                index: i,
                name: b.description().unwrap_or_default(),
                scale: b.scale().unwrap_or(1.0),
                offset: b.offset().unwrap_or(0.0),
                nodata: b.no_data_value(),
                data_type: b.band_type(),
                unit: b.unit(),
            });
        }
        Ok(Self { label: file.label.clone(), path: file.path.clone(), ds, grid, bands })
    }

    /// Find a band by 1-based index (`"4"`, `"b4"`) or by name (case-insensitive, `B04` also
    /// matches `B04_10m`).
    pub fn band(&self, sel: &str) -> R<usize> {
        let s = sel.trim();
        let digits = s.trim_start_matches(['b', 'B']);
        if let Ok(i) = digits.parse::<usize>()
            && (s.len() == digits.len() || s.len() == digits.len() + 1)
            && !self.bands.iter().any(|b| b.name.eq_ignore_ascii_case(s))
        {
            if (1..=self.bands.len()).contains(&i) {
                return Ok(i);
            }
            return Err(JobError::new(
                "invalid_input",
                format!("{} has {} band(s); band {i} does not exist", self.label, self.bands.len()),
            ));
        }
        let norm = sensor::normalize_band(s);
        self.bands.iter().find(|b| sensor::normalize_band(&b.name) == norm).map(|b| b.index).ok_or_else(
            || {
                JobError::new(
                    "invalid_input",
                    format!(
                        "{} has no band \"{s}\" (bands: {})",
                        self.label,
                        self.bands
                            .iter()
                            .map(|b| if b.name.is_empty() { b.index.to_string() } else { b.name.clone() })
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
            },
        )
    }
}

/// An input placed on the target grid: read directly with an offset, or through a warped VRT.
pub struct OnGrid<'a> {
    pub raster: &'a Raster,
    /// Dataset to read from (the raster itself, or a warped VRT on the target grid).
    warped: Option<Dataset>,
    /// Offset of the target grid's (0, 0) in the read dataset's pixel space.
    off: (isize, isize),
    size: (usize, usize),
    pub resampled: Option<Resampling>,
}

/// Run GDALWarp with command-line style arguments into `dst` (format from the arguments).
pub fn warp(srcs: &[&Dataset], dst: &Path, args: &[String]) -> R<Dataset> {
    let cargs: Vec<CString> =
        args.iter().map(|a| CString::new(a.as_str())).collect::<Result<_, _>>().map_err(err)?;
    let mut ptrs: Vec<*mut std::ffi::c_char> = cargs.iter().map(|a| a.as_ptr() as *mut _).collect();
    ptrs.push(ptr::null_mut());
    let d = CString::new(dst.to_string_lossy().as_ref()).map_err(err)?;
    // SAFETY: argv is NULL-terminated and outlives the options; source handles are valid.
    unsafe {
        let o = gdal_sys::GDALWarpAppOptionsNew(ptrs.as_mut_ptr(), ptr::null_mut());
        if o.is_null() {
            return Err(JobError::new("internal", "invalid warp options"));
        }
        let mut hs: Vec<gdal_sys::GDALDatasetH> = srcs.iter().map(|s| s.c_dataset()).collect();
        let mut usage = 0;
        let out =
            gdal_sys::GDALWarp(d.as_ptr(), ptr::null_mut(), hs.len() as i32, hs.as_mut_ptr(), o, &mut usage);
        gdal_sys::GDALWarpAppOptionsFree(o);
        if out.is_null() {
            return Err(JobError::new(
                "internal",
                format!("warping failed: {}", crate::import::last_error()),
            ));
        }
        Ok(Dataset::from_c_dataset(out))
    }
}

/// Warp arguments placing a source exactly on `g`.
pub fn grid_args(g: &Grid, method: Resampling) -> Vec<String> {
    let e = g.extent();
    let mut a: Vec<String> = vec![
        "-t_srs".into(),
        g.crs.clone(),
        "-te".into(),
        e[0].to_string(),
        e[1].to_string(),
        e[2].to_string(),
        e[3].to_string(),
        "-ts".into(),
        g.width.to_string(),
        g.height.to_string(),
        "-r".into(),
        method.gdal().into(),
        "-q".into(),
    ];
    a.extend(["-wo".into(), "INIT_DEST=NO_DATA".into()]);
    a
}

impl<'a> OnGrid<'a> {
    /// Place `raster` on `target`. `method` is required unless the grids align; `class_bands`
    /// forces nearest neighbour (quality and class bands).
    pub fn new(
        raster: &'a Raster,
        target: &Grid,
        method: Option<Resampling>,
        class_bands: bool,
        scratch: &Path,
        param: &str,
    ) -> R<Self> {
        if let Some(off) = target.offset_in(&raster.grid) {
            return Ok(Self {
                raster,
                warped: None,
                off,
                size: (raster.grid.width, raster.grid.height),
                resampled: None,
            });
        }
        let method = if class_bands {
            Resampling::Nearest
        } else {
            method.ok_or_else(|| {
                JobError::choice(
                    param,
                    format!(
                        "{} is on a different grid (CRS, cell size or alignment) than the result; choose how to resample it",
                        raster.label
                    ),
                    &Resampling::CHOICES,
                )
            })?
        };
        std::fs::create_dir_all(scratch).map_err(err)?;
        let vrt = scratch.join(format!("warp-{}.vrt", ulid::Ulid::generate()));
        let mut args = vec!["-of".to_string(), "VRT".into()];
        args.extend(grid_args(target, method));
        // Keep NoData: the warped VRT inherits the source NoData per band.
        let ds = warp(&[&raster.ds], &vrt, &args)?;
        Ok(Self {
            raster,
            warped: Some(ds),
            off: (0, 0),
            size: (target.width, target.height),
            resampled: Some(method),
        })
    }

    fn ds(&self) -> &Dataset {
        self.warped.as_ref().unwrap_or(&self.raster.ds)
    }

    /// Read target rows `[row0, row0 + rows)` of a band as physical values (NaN = NoData,
    /// outside the source = NaN). `raw` skips scale and offset.
    pub fn read(&self, band: usize, row0: usize, rows: usize, width: usize, raw: bool) -> R<Vec<f64>> {
        self.read_at(band, 0, row0, width, rows, raw)
    }

    /// Like [`read`](Self::read) for the target window starting at column `col0`.
    pub fn read_at(
        &self,
        band: usize,
        col0: usize,
        row0: usize,
        width: usize,
        rows: usize,
        raw: bool,
    ) -> R<Vec<f64>> {
        let info = &self.raster.bands[band - 1];
        let (sw, sh) = (self.size.0 as isize, self.size.1 as isize);
        let (c0, r0) = (self.off.0 + col0 as isize, self.off.1 + row0 as isize);
        let (rc0, rc1) = (c0.max(0), (c0 + width as isize).min(sw));
        let (rr0, rr1) = (r0.max(0), (r0 + rows as isize).min(sh));
        if rc0 >= rc1 || rr0 >= rr1 {
            return Ok(vec![f64::NAN; rows * width]);
        }
        let (w, h) = ((rc1 - rc0) as usize, (rr1 - rr0) as usize);
        let b = self.ds().rasterband(band).map_err(err)?;
        let buf = b.read_as::<f64>((rc0, rr0), (w, h), (w, h), None).map_err(err)?;
        let nd = b.no_data_value().or(info.nodata);
        let value = |v: f64| {
            if !v.is_finite() || nd == Some(v) {
                f64::NAN
            } else if raw {
                v
            } else {
                v * info.scale + info.offset
            }
        };
        if w == width && h == rows {
            let (_, mut out) = buf.into_shape_and_vec();
            out.iter_mut().for_each(|v| *v = value(*v));
            return Ok(out);
        }
        let mut out = vec![f64::NAN; rows * width];
        let data = buf.data();
        let offset = (rc0 - c0) as usize;
        for y in 0..h {
            let ty = (rr0 - r0) as usize + y;
            let start = ty * width + offset;
            for (dst, &src) in out[start..start + w].iter_mut().zip(&data[y * w..(y + 1) * w]) {
                *dst = value(src);
            }
        }
        Ok(out)
    }
}

/// Output pixel type.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OutType {
    /// Float32 with NoData −9999.
    Float,
    /// The source's type and NoData (values written as stored).
    Keep(GdalDataType, f64),
}

/// Strip-by-strip GeoTIFF writer with a digest of grid and values.
pub struct RasterWriter {
    ds: Dataset,
    pub path: PathBuf,
    pub grid: Grid,
    pub bands: usize,
    ty: OutType,
    hasher: Sha256,
    pub valid: Vec<u64>,
    pub min: Vec<f64>,
    pub max: Vec<f64>,
    pub sum: Vec<f64>,
}

impl RasterWriter {
    pub fn create(dir: &Path, grid: &Grid, names: &[String], ty: OutType) -> R<Self> {
        if grid.cells() > MAX_CELLS {
            return Err(JobError::new(
                "invalid_input",
                format!("the result would have {} cells (limit {MAX_CELLS})", grid.cells()),
            )
            .action("Use a smaller area or larger cells."));
        }
        std::fs::create_dir_all(dir).map_err(err)?;
        let path = dir.join("result.tif");
        let _ = std::fs::remove_file(&path);
        let drv = DriverManager::get_driver_by_name("GTiff").map_err(err)?;
        let mut opts =
            vec!["TILED=YES", "BLOCKXSIZE=256", "BLOCKYSIZE=256", "COMPRESS=DEFLATE", "BIGTIFF=IF_SAFER"];
        if grid.width >= 1024 && grid.cells() >= 1_048_576 {
            opts.push("NUM_THREADS=4");
        }
        if matches!(ty, OutType::Float) {
            opts.push("PREDICTOR=3");
        }
        let co = RasterCreationOptions::from_iter(opts);
        let n = names.len().max(1);
        let mut ds = match ty {
            OutType::Float => {
                drv.create_with_band_type_with_options::<f32, _>(&path, grid.width, grid.height, n, &co)
            }
            OutType::Keep(t, _) => create_typed(&drv, &path, grid, n, t, &co),
        }
        .map_err(err)?;
        ds.set_geo_transform(&grid.gt).map_err(err)?;
        ds.set_spatial_ref(&SpatialRef::from_definition(&grid.crs).map_err(err)?).map_err(err)?;
        let nd = match ty {
            OutType::Float => NODATA,
            OutType::Keep(_, nd) => nd,
        };
        for (i, name) in names.iter().enumerate() {
            let mut b = ds.rasterband(i + 1).map_err(err)?;
            b.set_no_data_value(Some(nd)).map_err(err)?;
            if !name.is_empty() {
                b.set_description(name).map_err(err)?;
            }
        }
        let mut hasher = Sha256::new();
        hasher.update(grid.crs.as_bytes());
        for v in grid.gt {
            hasher.update(v.to_le_bytes());
        }
        hasher.update((grid.width as u64).to_le_bytes());
        hasher.update((grid.height as u64).to_le_bytes());
        Ok(Self {
            ds,
            path,
            grid: grid.clone(),
            bands: n,
            ty,
            hasher,
            valid: vec![0; n],
            min: vec![f64::INFINITY; n],
            max: vec![f64::NEG_INFINITY; n],
            sum: vec![0.0; n],
        })
    }

    /// Set scale/offset/unit metadata of a band (Keep outputs carrying physical scaling).
    pub fn band_meta(&mut self, band: usize, scale: f64, offset: f64, unit: &str) -> R<()> {
        let mut b = self.ds.rasterband(band).map_err(err)?;
        if scale != 1.0 || offset != 0.0 {
            b.set_scale(scale).map_err(err)?;
            b.set_offset(offset).map_err(err)?;
        }
        if !unit.is_empty() {
            let u = CString::new(unit).map_err(err)?;
            // SAFETY: valid band handle and NUL-terminated string.
            unsafe { gdal_sys::GDALSetRasterUnitType(b.c_rasterband(), u.as_ptr()) };
        }
        Ok(())
    }

    pub fn meta(&mut self, key: &str, value: &str) -> R<()> {
        self.ds.set_metadata_item(key, value, "").map_err(err)
    }

    /// Write rows `[row0, row0 + rows)` of a band; NaN becomes NoData.
    pub fn write(&mut self, band: usize, row0: usize, rows: usize, values: &[f64]) -> R<()> {
        let w = self.grid.width;
        let i = band - 1;
        let nd = match self.ty {
            OutType::Float => NODATA,
            OutType::Keep(_, nd) => nd,
        };
        self.hasher.update((band as u32).to_le_bytes());
        self.hasher.update((row0 as u64).to_le_bytes());
        let mut b = self.ds.rasterband(band).map_err(err)?;
        match self.ty {
            OutType::Float => {
                let mut out: Vec<f32> = Vec::with_capacity(values.len());
                for v in values {
                    let x = if v.is_finite() { *v as f32 } else { NODATA as f32 };
                    if v.is_finite() {
                        self.valid[i] += 1;
                        self.sum[i] += x as f64;
                        self.min[i] = self.min[i].min(x as f64);
                        self.max[i] = self.max[i].max(x as f64);
                    }
                    out.push(x);
                }
                Self::hash_pixels(&mut self.hasher, &out, f32::to_le_bytes);
                let mut buf = Buffer::new((w, rows), out);
                b.write((0, row0 as isize), (w, rows), &mut buf).map_err(err)?;
            }
            OutType::Keep(t, _) => {
                let integer = !matches!(t, GdalDataType::Float32 | GdalDataType::Float64);
                let mut out: Vec<f64> = Vec::with_capacity(values.len());
                for v in values {
                    let x = if !v.is_finite() {
                        nd
                    } else if integer {
                        v.round()
                    } else {
                        *v
                    };
                    if v.is_finite() {
                        self.valid[i] += 1;
                        self.sum[i] += x;
                        self.min[i] = self.min[i].min(x);
                        self.max[i] = self.max[i].max(x);
                    }
                    out.push(x);
                }
                Self::hash_pixels(&mut self.hasher, &out, f64::to_le_bytes);
                let mut buf = Buffer::new((w, rows), out);
                b.write((0, row0 as isize), (w, rows), &mut buf).map_err(err)?;
            }
        }
        Ok(())
    }

    /// Write stored byte pixels, with the band's byte NoData value already in the strip.
    pub(super) fn write_bytes(&mut self, band: usize, row0: usize, rows: usize, pixels: &[u8]) -> R<()> {
        let OutType::Keep(GdalDataType::UInt8, nd) = self.ty else {
            return Err(JobError::new("internal", "byte pixels require an unsigned byte output band"));
        };
        let i = band - 1;
        self.hasher.update((band as u32).to_le_bytes());
        self.hasher.update((row0 as u64).to_le_bytes());
        // Keep writes have always hashed the values as little-endian doubles, including NoData.
        Self::hash_pixels(&mut self.hasher, pixels, |v| f64::from(v).to_le_bytes());
        for &value in pixels {
            let value = f64::from(value);
            if value != nd {
                self.valid[i] += 1;
                self.sum[i] += value;
                self.min[i] = self.min[i].min(value);
                self.max[i] = self.max[i].max(value);
            }
        }
        let mut buf = Buffer::new((self.grid.width, rows), pixels.to_vec());
        self.ds
            .rasterband(band)
            .map_err(err)?
            .write((0, row0 as isize), (self.grid.width, rows), &mut buf)
            .map_err(err)
    }

    fn hash_pixels<T: Copy, const N: usize>(
        hasher: &mut Sha256,
        pixels: &[T],
        to_le_bytes: impl Fn(T) -> [u8; N],
    ) {
        let mut bytes = [[0; N]; 256];
        for chunk in pixels.chunks(bytes.len()) {
            for (dst, &pixel) in bytes.iter_mut().zip(chunk) {
                *dst = to_le_bytes(pixel);
            }
            hasher.update(bytes[..chunk.len()].as_flattened());
        }
    }

    /// Flush and describe the result.
    pub fn finish(mut self, mut stats: Map<String, Value>, warnings: Vec<String>) -> R<RunOutput> {
        self.ds.flush_cache().map_err(err)?;
        let digest = hex::encode(self.hasher.clone().finalize());
        let bands: Vec<Value> = (0..self.bands)
            .map(|i| {
                json!({
                    "valid": self.valid[i],
                    "min": if self.valid[i] > 0 { json!(self.min[i]) } else { Value::Null },
                    "max": if self.valid[i] > 0 { json!(self.max[i]) } else { Value::Null },
                    "mean": if self.valid[i] > 0 { json!(self.sum[i] / self.valid[i] as f64) } else { Value::Null },
                })
            })
            .collect();
        stats.insert("grid".into(), self.grid.to_json());
        stats.insert("cells".into(), json!(self.grid.cells()));
        stats.insert("bands".into(), Value::Array(bands));
        let crs = self.grid.crs.clone();
        drop(self.ds);
        Ok(RunOutput {
            kind: "raster".into(),
            path: self.path,
            layer: String::new(),
            feature_count: 0,
            geometry_type: "None".into(),
            fields: vec![],
            crs: crs.clone(),
            working_crs: crs,
            digest,
            stats,
            warnings,
        })
    }
}

fn create_typed(
    drv: &gdal::Driver,
    path: &Path,
    g: &Grid,
    n: usize,
    t: GdalDataType,
    co: &RasterCreationOptions,
) -> gdal::errors::Result<Dataset> {
    use GdalDataType as T;
    match t {
        T::UInt8 => drv.create_with_band_type_with_options::<u8, _>(path, g.width, g.height, n, co),
        T::Int8 => drv.create_with_band_type_with_options::<i8, _>(path, g.width, g.height, n, co),
        T::UInt16 => drv.create_with_band_type_with_options::<u16, _>(path, g.width, g.height, n, co),
        T::Int16 => drv.create_with_band_type_with_options::<i16, _>(path, g.width, g.height, n, co),
        T::UInt32 => drv.create_with_band_type_with_options::<u32, _>(path, g.width, g.height, n, co),
        T::Int32 => drv.create_with_band_type_with_options::<i32, _>(path, g.width, g.height, n, co),
        T::Float64 => drv.create_with_band_type_with_options::<f64, _>(path, g.width, g.height, n, co),
        _ => drv.create_with_band_type_with_options::<f32, _>(path, g.width, g.height, n, co),
    }
}

/// A NoData value for a type when the source has none.
pub fn default_nodata(t: GdalDataType) -> f64 {
    use GdalDataType as T;
    match t {
        T::UInt8 => 255.0,
        T::Int8 => -128.0,
        T::UInt16 => 65535.0,
        T::Int16 => -32768.0,
        T::UInt32 => 4_294_967_295.0,
        T::Int32 => -2_147_483_648.0,
        _ => NODATA,
    }
}

/// Iterate strips `(row0, rows)` over a grid, checking cancellation and reporting progress.
pub fn strips(g: &Grid, ctx: &mut Ctx, stage: &str) -> Vec<(usize, usize)> {
    ctx.stage(stage, Some(g.height as u64));
    (0..g.height).step_by(STRIP_ROWS).map(|r| (r, STRIP_ROWS.min(g.height - r))).collect()
}

/// Rasterize polygons onto a grid window (pixel-centre rule, or every touched pixel).
pub fn mask_polygons(g: &Grid, geoms: &[gdal::vector::Geometry], all_touched: bool) -> R<Vec<u8>> {
    let mem = DriverManager::get_driver_by_name("MEM").map_err(err)?;
    let mut md = mem.create_with_band_type::<u8, _>("", g.width, g.height, 1).map_err(err)?;
    md.set_geo_transform(&g.gt).map_err(err)?;
    if !geoms.is_empty() {
        let opts = gdal::raster::RasterizeOptions { all_touched, ..Default::default() };
        gdal::raster::rasterize(&mut md, &[1], geoms, &vec![1.0; geoms.len()], Some(opts)).map_err(err)?;
    }
    let buf = md
        .rasterband(1)
        .map_err(err)?
        .read_as::<u8>((0, 0), (g.width, g.height), (g.width, g.height), None)
        .map_err(err)?;
    Ok(buf.data().to_vec())
}
