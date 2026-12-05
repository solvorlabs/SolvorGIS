//! Elevation sources, terrain tiles and line profiles (decision 0020).
//!
//! The **registry** lists every DEM a project can use: the public data set's elevation entries
//! and the project's single-band rasters. It gives each one's native grid spacing, vertical
//! units, vertical datum, bounds and documentation. Analysis always reads the native grid;
//! the map's 3D terrain uses **Terrain-RGB tiles** rendered from the same file. A **profile**
//! samples a line at an explicit interval along the ellipsoid with an explicit interpolation,
//! and reports NoData as gaps, never as zero.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use gdal::{
    Dataset, DriverManager,
    raster::{Buffer, RasterCreationOptions},
    spatial_ref::SpatialRef,
};
use geographiclib_rs::{DirectGeodesic, Geodesic, InverseGeodesic};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{analysis::terrain::VerticalUnits, blobs::Blobs, crs, model::DatasetRecord};

const ORIGIN: f64 = 20_037_508.342_789_244;
pub const MAX_PROFILE_SAMPLES: usize = 10_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ElevationSource {
    /// `public:<logicalId>` or `user:<datasetId>`.
    pub id: String,
    pub title: String,
    pub crs: String,
    /// Native grid spacing in metres [x, y] (for a geographic grid: at the centre latitude).
    pub spacing_m: [f64; 2],
    /// Native spacing as written by the provider (e.g. "1 arc-second (≈30 m)").
    pub spacing_label: String,
    pub vertical_units: Option<VerticalUnits>,
    pub vertical_datum: Option<String>,
    /// [w, s, e, n] in EPSG:4326.
    pub bounds: [f64; 4],
    pub width: usize,
    pub height: usize,
    pub documentation: String,
    #[serde(skip)]
    pub path: PathBuf,
}

fn describe(
    path: &Path,
    id: String,
    title: String,
    units: Option<VerticalUnits>,
    datum: Option<String>,
    label: Option<String>,
    doc: String,
) -> Result<ElevationSource> {
    let ds = Dataset::open(path)?;
    let gt = ds.geo_transform()?;
    let (w, h) = ds.raster_size();
    let info = crs::identify(&ds.spatial_ref()?);
    let def = info.epsg.map(|e| format!("EPSG:{e}")).unwrap_or(info.wkt.clone());
    let ext = [
        gt[0].min(gt[0] + gt[1] * w as f64),
        (gt[3] + gt[5] * h as f64).min(gt[3]),
        gt[0].max(gt[0] + gt[1] * w as f64),
        gt[3].max(gt[3] + gt[5] * h as f64),
    ];
    let bounds = crs::Transformer::new(&def, "EPSG:4326", None)?.bbox(ext)?;
    let srs = SpatialRef::from_definition(&def)?;
    let spacing = if srs.is_geographic() {
        let lat = ((bounds[1] + bounds[3]) / 2.0).to_radians();
        [gt[1].abs() * 111_320.0 * lat.cos(), gt[5].abs() * 110_574.0]
    } else {
        let u = srs.linear_units();
        [gt[1].abs() * u, gt[5].abs() * u]
    };
    let units = units.or_else(|| ds.rasterband(1).ok().and_then(|b| VerticalUnits::parse(&b.unit())));
    Ok(ElevationSource {
        id,
        title,
        crs: def,
        spacing_m: [(spacing[0] * 100.0).round() / 100.0, (spacing[1] * 100.0).round() / 100.0],
        spacing_label: label.unwrap_or_else(|| format!("{:.1} m", spacing[0])),
        vertical_units: units,
        vertical_datum: datum,
        bounds,
        width: w,
        height: h,
        documentation: doc,
        path: path.to_path_buf(),
    })
}

/// Elevation entries of a public data set catalog.
pub fn public_sources(catalog: &Value, resolve: &dyn Fn(&str) -> Option<PathBuf>) -> Vec<ElevationSource> {
    let mut out = Vec::new();
    for d in catalog["datasets"].as_array().into_iter().flatten() {
        if d["kind"] != "elevation" {
            continue;
        }
        let Some(rel) = d["raster"]["path"].as_str() else { continue };
        let Some(path) = resolve(rel) else { continue };
        let doc = format!(
            "{} Licence: {}. {}",
            d["description"].as_str().unwrap_or(""),
            d["licence"].as_str().unwrap_or("see provider"),
            d["attribution"].as_str().unwrap_or("")
        );
        if let Ok(s) = describe(
            &path,
            format!("public:{}", d["logicalId"].as_str().unwrap_or("")),
            d["title"].as_str().unwrap_or("Elevation").to_string(),
            d["raster"]["units"].as_str().and_then(VerticalUnits::parse),
            d["raster"]["verticalDatum"].as_str().map(str::to_string),
            d["resolution"].as_str().map(str::to_string),
            doc.trim().to_string(),
        ) {
            out.push(s);
        }
    }
    out
}

/// Single-band rasters of a project as elevation sources.
pub fn user_sources(records: &[DatasetRecord], blobs: &Blobs) -> Vec<ElevationSource> {
    records
        .iter()
        .filter(|r| r.raster.as_ref().is_some_and(|ri| ri.bands == 1))
        // Grids tagged as something else (a population grid) are not elevation models.
        .filter(|r| {
            r.lineage.first().and_then(|l| l.detail.get("kind")).and_then(Value::as_str) != Some("population")
        })
        .filter_map(|r| {
            let ri = r.raster.as_ref()?;
            let path = blobs.path(&ri.sha256).ok()?;
            let first = r.lineage.first();
            let source =
                first.and_then(|l| l.detail.get("source")).and_then(Value::as_str).unwrap_or("imported file");
            let datum =
                first.and_then(|l| l.detail.get("verticalDatum")).and_then(Value::as_str).map(str::to_string);
            let doc = match &datum {
                Some(d) => format!("Imported from {source}. Heights above {d}."),
                None => format!("Imported from {source}. Vertical datum not recorded."),
            };
            describe(
                &path,
                format!("user:{}", r.id),
                r.name.clone(),
                ri.unit.as_deref().and_then(VerticalUnits::parse),
                datum,
                None,
                doc,
            )
            .ok()
        })
        .collect()
}

/// A Terrain-RGB (Mapbox encoding) PNG of z/x/y: height = −10000 + (R·65536 + G·256 + B) · 0.1 m.
/// NoData and areas outside the DEM encode 0 m. Values are bilinear from the native grid.
pub fn terrain_tile(
    dem: &Path,
    units: Option<VerticalUnits>,
    z: u8,
    x: u32,
    y: u32,
) -> Result<Option<Vec<u8>>> {
    if z > 22 || x >= (1 << z) || y >= (1 << z) {
        bail!("tile out of range");
    }
    let res = 2.0 * ORIGIN / (256.0 * (1u64 << z) as f64);
    let minx = -ORIGIN + x as f64 * 256.0 * res;
    let maxy = ORIGIN - y as f64 * 256.0 * res;
    let src = Dataset::open(dem)?;
    let mem = DriverManager::get_driver_by_name("MEM")?;
    let mut dst = mem.create_with_band_type::<f32, _>("", 256, 256, 1)?;
    dst.set_geo_transform(&[minx, res, 0.0, maxy, 0.0, -res])?;
    dst.set_spatial_ref(&SpatialRef::from_epsg(3857)?)?;
    {
        let mut b = dst.rasterband(1)?;
        b.set_no_data_value(Some(f64::NAN))?;
        b.fill(f64::NAN, None)?;
    }
    let args: Vec<String> =
        ["-r", "bilinear", "-dstnodata", "nan", "-wo", "INIT_DEST=NO_DATA", "-q"].map(String::from).to_vec();
    warp_into(&src, &dst, &args)?;
    let tile = dst.rasterband(1)?.read_as::<f32>((0, 0), (256, 256), (256, 256), None)?;
    let v = tile.data();
    if v.iter().all(|x| !x.is_finite()) {
        return Ok(None);
    }
    let k = units.map(|u| u.metres()).unwrap_or(1.0);
    let mut planes = [vec![0u8; 65536], vec![0u8; 65536], vec![0u8; 65536]];
    for (i, h) in v.iter().enumerate() {
        let m = if h.is_finite() { *h as f64 * k } else { 0.0 };
        let code = (((m + 10_000.0) * 10.0).round().clamp(0.0, 16_777_215.0)) as u32;
        planes[0][i] = (code >> 16) as u8;
        planes[1][i] = ((code >> 8) & 255) as u8;
        planes[2][i] = (code & 255) as u8;
    }
    let out = mem.create_with_band_type::<u8, _>("", 256, 256, 3)?;
    for (b, p) in planes.into_iter().enumerate() {
        let mut buf = Buffer::new((256, 256), p);
        out.rasterband(b + 1)?.write((0, 0), (256, 256), &mut buf)?;
    }
    let name = format!("/vsimem/solvor-terrain-{}.png", ulid::Ulid::generate());
    out.create_copy(&DriverManager::get_driver_by_name("PNG")?, &name, &RasterCreationOptions::new())?;
    Ok(Some(gdal::vsi::get_vsi_mem_file_bytes_owned(&name).map_err(|e| anyhow!("png encode failed: {e}"))?))
}

fn warp_into(src: &Dataset, dst: &Dataset, args: &[String]) -> Result<()> {
    let cargs: Vec<std::ffi::CString> =
        args.iter().map(|a| std::ffi::CString::new(a.as_str())).collect::<std::result::Result<_, _>>()?;
    let mut ptrs: Vec<*mut std::ffi::c_char> = cargs.iter().map(|a| a.as_ptr() as *mut _).collect();
    ptrs.push(std::ptr::null_mut());
    // SAFETY: NULL-terminated argv; handles valid for the call.
    unsafe {
        let o = gdal_sys::GDALWarpAppOptionsNew(ptrs.as_mut_ptr(), std::ptr::null_mut());
        if o.is_null() {
            bail!("invalid warp options");
        }
        let mut srcs = [src.c_dataset()];
        let mut usage = 0;
        let r = gdal_sys::GDALWarp(std::ptr::null(), dst.c_dataset(), 1, srcs.as_mut_ptr(), o, &mut usage);
        gdal_sys::GDALWarpAppOptionsFree(o);
        if r.is_null() {
            bail!("terrain tile warp failed: {}", crate::import::last_error());
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Interpolation {
    /// Between the four surrounding cell centres; NoData if any of them is NoData.
    #[default]
    Bilinear,
    /// The value of the cell containing the point.
    Nearest,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileRequest {
    /// [[lon, lat], …] in EPSG:4326.
    pub line: Vec<[f64; 2]>,
    pub interval_m: f64,
    #[serde(default)]
    pub interpolation: Interpolation,
    /// Elevation source id (`public:…` or `user:…`).
    pub source: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSample {
    pub distance_m: f64,
    pub lon: f64,
    pub lat: f64,
    /// Metres; None on NoData or outside the DEM (a gap).
    pub elevation_m: Option<f64>,
}

/// Points every `interval_m` along the geodesic polyline, plus its end.
pub fn sample_points(line: &[[f64; 2]], interval_m: f64) -> Result<Vec<(f64, f64, f64)>> {
    if line.len() < 2 {
        bail!("a profile needs a line of at least two points");
    }
    if !(interval_m.is_finite() && interval_m > 0.0) {
        bail!("the sampling interval must be a positive distance in metres");
    }
    let g = Geodesic::wgs84();
    let mut out = vec![(0.0, line[0][0], line[0][1])];
    let mut done = 0.0;
    let mut next = interval_m;
    for seg in line.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        let (s12, azi1, _azi2, _a12): (f64, f64, f64, f64) = g.inverse(a[1], a[0], b[1], b[0]);
        while next < done + s12 - 1e-9 {
            let (lat, lon): (f64, f64) = g.direct(a[1], a[0], azi1, next - done);
            out.push((next, lon, lat));
            next += interval_m;
            if out.len() > MAX_PROFILE_SAMPLES {
                bail!("more than {MAX_PROFILE_SAMPLES} samples; use a longer interval");
            }
        }
        done += s12;
    }
    let last = line[line.len() - 1];
    if (out.last().map(|p| p.0).unwrap_or(0.0) - done).abs() > 1e-6 {
        out.push((done, last[0], last[1]));
    }
    Ok(out)
}

/// Sample a DEM along a line; returns samples and summary statistics.
pub fn profile(src: &ElevationSource, req: &ProfileRequest) -> Result<Value> {
    let pts = sample_points(&req.line, req.interval_m)?;
    let ds = Dataset::open(&src.path)?;
    let gt = ds.geo_transform()?;
    let (w, h) = ds.raster_size();
    let band = ds.rasterband(1)?;
    let nd = band.no_data_value();
    let (scale, offset) = (band.scale().unwrap_or(1.0), band.offset().unwrap_or(0.0));
    let k = src.vertical_units.map(|u| u.metres()).unwrap_or(1.0);
    let t = crs::Transformer::new("EPSG:4326", &src.crs, None)?;
    let value = |v: f64| {
        if !v.is_finite() || nd.is_some_and(|n| v == n) { None } else { Some((v * scale + offset) * k) }
    };
    let read = |c: isize, r: isize| -> Option<f64> {
        if c < 0 || r < 0 || c >= w as isize || r >= h as isize {
            return None;
        }
        let mut pixel = [0.0];
        band.read_into_slice((c, r), (1, 1), (1, 1), &mut pixel, None).ok()?;
        value(pixel[0])
    };
    let mut samples = Vec::with_capacity(pts.len());
    for (d, lon, lat) in pts {
        let (x, y) = t.point(lon, lat)?;
        let (px, py) = ((x - gt[0]) / gt[1], (y - gt[3]) / gt[5]);
        let z = match req.interpolation {
            Interpolation::Nearest => read(px.floor() as isize, py.floor() as isize),
            Interpolation::Bilinear => {
                let (fx, fy) = (px - 0.5, py - 0.5);
                let (c0, r0) = (fx.floor() as isize, fy.floor() as isize);
                let (tx, ty) = (fx - c0 as f64, fy - r0 as f64);
                let mut pixels = [0.0; 4];
                let values = if c0 < 0 || r0 < 0 || c0 >= w as isize - 1 || r0 >= h as isize - 1 {
                    [None; 4]
                } else if band.read_into_slice((c0, r0), (2, 2), (2, 2), &mut pixels, None).is_ok() {
                    pixels.map(value)
                } else {
                    [read(c0, r0), read(c0 + 1, r0), read(c0, r0 + 1), read(c0 + 1, r0 + 1)]
                };
                match values {
                    [Some(a), Some(b), Some(c), Some(e)] => Some(
                        a * (1.0 - tx) * (1.0 - ty) + b * tx * (1.0 - ty) + c * (1.0 - tx) * ty + e * tx * ty,
                    ),
                    _ => None,
                }
            }
        };
        samples.push(ProfileSample {
            distance_m: (d * 1000.0).round() / 1000.0,
            lon,
            lat,
            elevation_m: z.map(|v| (v * 1000.0).round() / 1000.0),
        });
    }
    let vals: Vec<f64> = samples.iter().filter_map(|s| s.elevation_m).collect();
    let (mut gain, mut loss) = (0.0, 0.0);
    for p in samples.windows(2) {
        if let (Some(a), Some(b)) = (p[0].elevation_m, p[1].elevation_m) {
            if b > a { gain += b - a } else { loss += a - b }
        }
    }
    let gaps = samples.iter().filter(|s| s.elevation_m.is_none()).count();
    Ok(json!({
        "source": src.id, "verticalUnits": src.vertical_units, "verticalDatum": src.vertical_datum,
        "intervalM": req.interval_m, "interpolation": req.interpolation,
        "lengthM": samples.last().map(|s| s.distance_m).unwrap_or(0.0),
        "minM": vals.iter().copied().fold(None, |m: Option<f64>, v| Some(m.map_or(v, |x| x.min(v)))),
        "maxM": vals.iter().copied().fold(None, |m: Option<f64>, v| Some(m.map_or(v, |x| x.max(v)))),
        "gainM": (gain * 1000.0_f64).round() / 1000.0, "lossM": (loss * 1000.0_f64).round() / 1000.0,
        "gaps": gaps, "samples": samples,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_sampling_along_the_ellipsoid() {
        // 0.01° of latitude at the equator ≈ 1105.7 m: 100 m steps give 12 samples (with end).
        let pts = sample_points(&[[0.0, 0.0], [0.0, 0.01]], 100.0).unwrap();
        assert_eq!(pts.len(), 13);
        assert!((pts[1].0 - 100.0).abs() < 1e-9);
        assert!((pts.last().unwrap().0 - 1105.74).abs() < 0.05, "{:?}", pts.last());
        // Distances continue across vertices.
        let p2 = sample_points(&[[0.0, 0.0], [0.0, 0.001], [0.001, 0.001]], 50.0).unwrap();
        assert!(p2.windows(2).all(|w| w[1].0 > w[0].0));
        assert!(sample_points(&[[0.0, 0.0]], 10.0).is_err());
        assert!(sample_points(&[[0.0, 0.0], [1.0, 0.0]], 0.0).is_err());
    }
}
