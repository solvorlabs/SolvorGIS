//! Web Mercator PNG tiles rendered from imported rasters (COG/GeoTIFF/JPEG2000 → COG).
//!
//! GDAL warps the 256×256 tile window from the source (honouring NoData), then values are
//! stretched with the per-band statistics recorded at import: one band → grey, three or more →
//! RGB of bands 1–3. NoData and outside pixels are transparent.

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

fn warp_into(src: &Dataset, dst: &Dataset) -> Result<()> {
    let mut args: Vec<String> =
        ["-r", "bilinear", "-dstnodata", "nan", "-wo", "INIT_DEST=NO_DATA", "-q"].map(String::from).to_vec();
    if src.raster_count() != dst.raster_count() {
        for b in 1..=dst.raster_count() {
            args.extend(["-srcband".into(), b.to_string(), "-dstband".into(), b.to_string()]);
        }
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

/// Render tile z/x/y; None when the tile has no data.
pub fn render_tile(cog: &Path, info: &RasterInfo, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>> {
    if z > 24 || x >= (1 << z) || y >= (1 << z) {
        bail!("tile out of range");
    }
    let res = 2.0 * ORIGIN / (256.0 * (1u64 << z) as f64);
    let minx = -ORIGIN + x as f64 * 256.0 * res;
    let maxy = ORIGIN - y as f64 * 256.0 * res;
    let bands = info.bands.clamp(1, 3);
    let use_rgb = info.bands >= 3;
    let mem = DriverManager::get_driver_by_name("MEM")?;
    let mut dst = mem.create_with_band_type::<f32, _>("", 256, 256, if use_rgb { 3 } else { 1 })?;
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
        warp_into(&open[&key], &dst)
    })?;
    let n = 256 * 256;
    let mut planes: Vec<Vec<f32>> = Vec::new();
    for b in 1..=(if use_rgb { 3 } else { 1 }) {
        planes.push(dst.rasterband(b)?.read_as::<f32>((0, 0), (256, 256), (256, 256), None)?.data().to_vec());
    }
    let stats: Vec<[f64; 2]> =
        (0..bands).map(|i| info.stats.get(i).copied().unwrap_or([0.0, 255.0])).collect();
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
        } else {
            let v = st(0, vals[0]);
            (v, v, v)
        };
        rgba[i * 4] = r;
        rgba[i * 4 + 1] = g;
        rgba[i * 4 + 2] = b;
        rgba[i * 4 + 3] = 255;
    }
    if !any {
        return Ok(None);
    }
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
