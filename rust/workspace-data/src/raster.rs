//! Web Mercator PNG tiles rendered from imported rasters (COG/GeoTIFF/JPEG2000 → COG).
//!
//! GDAL warps the 256×256 tile window from the source (honouring NoData), then values are
//! stretched for display: one band → grey or a colour ramp, three bands → RGB. Without a style
//! the first three bands (or the only one) are stretched with the 2–98 % percentiles recorded at
//! import. A [`RenderStyle`] picks bands (true colour, false colour, any order), the stretch per
//! band and a ramp. Display styling never changes stored values: analysis and identify read the
//! file, not the tiles. NoData and outside pixels are transparent.

use std::{cell::RefCell, collections::HashMap, ffi::CString, path::Path, ptr};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    Dataset, DriverManager,
    raster::{Buffer, RasterCreationOptions},
    spatial_ref::SpatialRef,
};

use crate::model::RasterInfo;

const ORIGIN: f64 = 20_037_508.342_789_244;

thread_local! {
    static OPEN: RefCell<HashMap<String, Dataset>> = RefCell::new(HashMap::new());
}

pub fn close_all() {
    OPEN.with(|o| o.borrow_mut().clear());
}

/// Display style of a raster layer (tile URL query: `b=4,3,2&s=lo,hi;lo,hi;lo,hi&cm=ndvi`).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RenderStyle {
    /// 1-based bands: one (grey/ramp) or three (RGB).
    pub bands: Vec<usize>,
    /// Stretch per shown band, in stored values.
    pub stretch: Vec<[f64; 2]>,
    /// Ramp for one band: gray | viridis | ndvi | rdbu | thermal.
    pub colormap: Option<String>,
}

impl RenderStyle {
    /// Parse `b`, `s` and `cm` query values; invalid parts are ignored.
    pub fn parse(b: Option<&str>, s: Option<&str>, cm: Option<&str>) -> Self {
        let bands: Vec<usize> = b
            .map(|b| b.split(',').filter_map(|x| x.trim().parse().ok()).filter(|x| *x >= 1).collect())
            .unwrap_or_default();
        let stretch = s
            .map(|s| {
                s.split(';')
                    .filter_map(|p| {
                        let (a, b) = p.split_once(',')?;
                        Some([a.trim().parse().ok()?, b.trim().parse().ok()?])
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self { bands, stretch, colormap: cm.filter(|c| !c.is_empty()).map(str::to_string) }
    }
}

/// A named colour ramp: stops at positions 0–1.
type Ramp = (&'static str, &'static [(f64, [u8; 3])]);

const RAMPS: &[Ramp] = &[
    ("gray", &[(0.0, [0, 0, 0]), (1.0, [255, 255, 255])]),
    (
        "viridis",
        &[
            (0.0, [68, 1, 84]),
            (0.25, [59, 82, 139]),
            (0.5, [33, 145, 140]),
            (0.75, [94, 201, 98]),
            (1.0, [253, 231, 37]),
        ],
    ),
    (
        "ndvi",
        &[
            (0.0, [140, 81, 10]),
            (0.35, [223, 194, 125]),
            (0.5, [246, 232, 195]),
            (0.65, [128, 205, 120]),
            (1.0, [0, 104, 55]),
        ],
    ),
    (
        "rdbu",
        &[
            (0.0, [178, 24, 43]),
            (0.25, [239, 138, 98]),
            (0.5, [247, 247, 247]),
            (0.75, [103, 169, 207]),
            (1.0, [33, 102, 172]),
        ],
    ),
    (
        "thermal",
        &[
            (0.0, [49, 54, 149]),
            (0.25, [116, 173, 209]),
            (0.5, [255, 255, 191]),
            (0.75, [244, 109, 67]),
            (1.0, [165, 0, 38]),
        ],
    ),
];

/// Colour of a ramp at t ∈ [0, 1].
pub fn ramp(name: &str, t: f64) -> [u8; 3] {
    let stops = RAMPS.iter().find(|r| r.0 == name).map(|r| r.1).unwrap_or(RAMPS[0].1);
    let t = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if t <= b {
            let f = if b > a { (t - a) / (b - a) } else { 0.0 };
            return [0, 1, 2].map(|i| (ca[i] as f64 + (cb[i] as f64 - ca[i] as f64) * f).round() as u8);
        }
    }
    stops[stops.len() - 1].1
}

fn warp_into(src: &Dataset, dst: &Dataset, bands: &[usize]) -> Result<()> {
    let mut args: Vec<String> =
        ["-r", "bilinear", "-dstnodata", "nan", "-wo", "INIT_DEST=NO_DATA", "-q"].map(String::from).to_vec();
    for (i, b) in bands.iter().enumerate() {
        args.extend(["-srcband".into(), b.to_string(), "-dstband".into(), (i + 1).to_string()]);
    }
    let cargs: Vec<CString> =
        args.iter().map(|a| CString::new(a.as_str())).collect::<std::result::Result<_, _>>()?;
    let mut ptrs: Vec<*mut std::ffi::c_char> = cargs.iter().map(|a| a.as_ptr() as *mut _).collect();
    ptrs.push(ptr::null_mut());
    // SAFETY: argv NULL-terminated; handles valid for the call.
    unsafe {
        let o = gdal_sys::GDALWarpAppOptionsNew(ptrs.as_mut_ptr(), ptr::null_mut());
        if o.is_null() {
            bail!("invalid warp options");
        }
        let mut srcs = [src.c_dataset()];
        let mut usage = 0;
        let out = gdal_sys::GDALWarp(ptr::null(), dst.c_dataset(), 1, srcs.as_mut_ptr(), o, &mut usage);
        gdal_sys::GDALWarpAppOptionsFree(o);
        if out.is_null() {
            bail!("tile warp failed: {}", crate::import::last_error());
        }
    }
    Ok(())
}

/// Render tile z/x/y with the default style; None when the tile has no data.
pub fn render_tile(cog: &Path, info: &RasterInfo, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>> {
    render_tile_styled(cog, info, z, x, y, &RenderStyle::default())
}

/// Render an EPSG:3857 window (top-left corner, metres per pixel, size) of a raster with its
/// display style to straight RGBA; None when nothing in the window has data. Tiles and print
/// share this, so a printed raster looks like the map.
pub fn render_window_rgba(
    cog: &Path,
    info: &RasterInfo,
    top_left: [f64; 2],
    res: f64,
    w: usize,
    h: usize,
    style: &RenderStyle,
) -> Result<Option<Vec<u8>>> {
    let [minx, maxy] = top_left;
    let chosen: Vec<usize> = if style.bands.len() == 1 || style.bands.len() == 3 {
        if let Some(b) = style.bands.iter().find(|b| **b > info.bands) {
            bail!("band {b} does not exist ({} bands)", info.bands);
        }
        style.bands.clone()
    } else if info.bands >= 3 {
        vec![1, 2, 3]
    } else {
        vec![1]
    };
    let use_rgb = chosen.len() == 3;
    let mem = DriverManager::get_driver_by_name("MEM")?;
    let mut dst = mem.create_with_band_type::<f32, _>("", w, h, chosen.len())?;
    dst.set_geo_transform(&[minx, res, 0.0, maxy, 0.0, -res])?;
    dst.set_spatial_ref(&SpatialRef::from_epsg(3857)?)?;
    for b in 1..=dst.raster_count() {
        let mut band = dst.rasterband(b)?;
        band.set_no_data_value(Some(f64::NAN))?;
        band.fill(f64::NAN, None)?;
    }
    let key = cog.to_string_lossy().to_string();
    OPEN.with(|open| -> Result<()> {
        let mut open = open.borrow_mut();
        if !open.contains_key(&key) {
            open.insert(key.clone(), Dataset::open(cog).with_context(|| format!("open {}", cog.display()))?);
        }
        warp_into(&open[&key], &dst, &chosen)
    })?;
    let n = w * h;
    let mut planes: Vec<Vec<f32>> = Vec::new();
    for b in 1..=(if use_rgb { 3 } else { 1 }) {
        planes.push(dst.rasterband(b)?.read_as::<f32>((0, 0), (w, h), (w, h), None)?.data().to_vec());
    }
    let stats: Vec<[f64; 2]> = chosen
        .iter()
        .enumerate()
        .map(|(i, b)| {
            style.stretch.get(i).copied().filter(|s| s[1] > s[0]).unwrap_or_else(|| {
                info.percentiles
                    .get(b - 1)
                    .copied()
                    .filter(|p| p[1] > p[0])
                    .or(info.stats.get(b - 1).copied())
                    .unwrap_or([0.0, 255.0])
            })
        })
        .collect();
    let cm = style.colormap.as_deref().filter(|_| !use_rgb);
    let mut rgba = vec![0u8; n * 4];
    let mut any = false;
    for i in 0..n {
        let vals: Vec<f32> = planes.iter().map(|p| p[i]).collect();
        if vals.iter().any(|v| v.is_nan())
            || info.nodata.is_some_and(|nd| vals.iter().all(|v| (*v as f64 - nd).abs() < 1e-9))
        {
            continue;
        }
        any = true;
        let st = |k: usize, v: f32| -> u8 {
            let [lo, hi] = stats[k.min(stats.len() - 1)];
            if hi <= lo {
                return 128;
            }
            (((v as f64 - lo) / (hi - lo)).clamp(0.0, 1.0) * 255.0).round() as u8
        };
        let (r, g, b) = if use_rgb {
            (st(0, vals[0]), st(1, vals[1]), st(2, vals[2]))
        } else if let Some(name) = cm {
            let [lo, hi] = stats[0];
            let t = if hi > lo { (vals[0] as f64 - lo) / (hi - lo) } else { 0.5 };
            let c = ramp(name, t);
            (c[0], c[1], c[2])
        } else {
            let v = st(0, vals[0]);
            (v, v, v)
        };
        rgba[i * 4] = r;
        rgba[i * 4 + 1] = g;
        rgba[i * 4 + 2] = b;
        rgba[i * 4 + 3] = 255;
    }
    Ok(any.then_some(rgba))
}

/// Render tile z/x/y with a display style; None when the tile has no data.
pub fn render_tile_styled(
    cog: &Path,
    info: &RasterInfo,
    z: u8,
    x: u32,
    y: u32,
    style: &RenderStyle,
) -> Result<Option<Vec<u8>>> {
    if z > 24 || x >= (1 << z) || y >= (1 << z) {
        bail!("tile out of range");
    }
    let res = 2.0 * ORIGIN / (256.0 * (1u64 << z) as f64);
    let minx = -ORIGIN + x as f64 * 256.0 * res;
    let maxy = ORIGIN - y as f64 * 256.0 * res;
    let Some(rgba) = render_window_rgba(cog, info, [minx, maxy], res, 256, 256, style)? else {
        return Ok(None);
    };
    let mem = DriverManager::get_driver_by_name("MEM")?;
    let n = 256 * 256;
    let out = mem.create_with_band_type::<u8, _>("", 256, 256, 4)?;
    for c in 0..4 {
        let plane: Vec<u8> = (0..n).map(|i| rgba[i * 4 + c]).collect();
        let mut buf = Buffer::new((256, 256), plane);
        out.rasterband(c + 1)?.write((0, 0), (256, 256), &mut buf)?;
    }
    let name = format!("/vsimem/solvor-tile-{}.png", ulid::Ulid::generate());
    let png = DriverManager::get_driver_by_name("PNG")?;
    out.create_copy(&png, &name, &RasterCreationOptions::new())?;
    let bytes =
        gdal::vsi::get_vsi_mem_file_bytes_owned(&name).map_err(|e| anyhow!("png encode failed: {e}"))?;
    Ok(Some(bytes))
}
