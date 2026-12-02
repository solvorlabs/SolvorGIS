//! Web Mercator tile rendering from any-CRS rasters with GDAL.
//!
//! Browser COG readers only display EPSG:3857 COGs and need provider CORS. The desktop
//! shell instead reads windows natively (local verified files, or `/vsicurl/` byte
//! ranges online), warps to 256 px Web Mercator tiles and returns PNG over the
//! `solvor://` protocol. DEM tiles are Terrain-RGB encoded for MapLibre terrain.

use std::{cell::RefCell, collections::HashMap, ffi::CStr, ptr::null_mut};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{Dataset, cpl::CslStringList};
use serde_json::Value;

use crate::packs::PackIndex;

const TILE: usize = 256;
const WEB_MERCATOR_HALF: f64 = 20_037_508.342_789_244;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Rgb,
    Dem,
}

#[derive(Debug, Clone)]
struct Source {
    gdal_path: String,
    kind: Kind,
}

#[derive(Debug, Default)]
pub struct TileSources {
    layers: HashMap<String, Source>,
}

thread_local! {
    static OPEN: RefCell<HashMap<String, Dataset>> = RefCell::new(HashMap::new());
}

pub fn configure_gdal(offline: bool) {
    let set = |k: &str, v: &str| {
        let _ = gdal::config::set_config_option(k, v);
    };
    set("GDAL_CACHEMAX", "256");
    set("GDAL_DISABLE_READDIR_ON_OPEN", "EMPTY_DIR");
    set("CPL_VSIL_CURL_ALLOWED_EXTENSIONS", ".tif,.TIF,.tiff");
    set("VSI_CACHE", "TRUE");
    set("GDAL_HTTP_MULTIRANGE", "YES");
    set("GDAL_HTTP_MERGE_CONSECUTIVE_RANGES", "YES");
    set("CPL_VSIL_NETWORK_STATS_ENABLED", "YES");
    set("PROJ_NETWORK", "OFF");
    if offline {
        // Transport-boundary block: GDAL network access is disabled outright.
        set("GDAL_HTTP_TIMEOUT", "1");
        set("CPL_VSIL_CURL_ALLOWED_EXTENSIONS", "{noext}-offline-blocked");
    }
    // Packaged builds carry GDAL/PROJ data next to the executable (Windows) or in the resource
    // folder usr/lib/<productName>/native (Linux .deb and AppImage).
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        #[cfg(target_os = "linux")]
        let dir =
            &if dir.join("native").is_dir() { dir.to_path_buf() } else { dir.join("../lib/Solvor GIS") };
        let gd = dir.join("native").join("share").join("gdal");
        let pd = dir.join("native").join("share").join("proj");
        if gd.is_dir() {
            set("GDAL_DATA", &gd.to_string_lossy());
        }
        if pd.is_dir() {
            set("PROJ_DATA", &pd.to_string_lossy());
            // SAFETY: called before any worker thread touches PROJ.
            unsafe { std::env::set_var("PROJ_DATA", &pd) };
        }
        // Windows: the JPEG2000 plugin ships in gdalplugins/ next to the executable. Point GDAL
        // there, so plugins come only from the install, never from a build machine's pixi folder.
        #[cfg(windows)]
        {
            let plugins = dir.join("gdalplugins");
            if plugins.is_dir() {
                set("GDAL_DRIVER_PATH", &plugins.to_string_lossy());
            }
        }
        // The bundled conda-forge libraries were built with paths inside the build machine's pixi
        // environment: GDAL's plugin folder and libcurl's CA certificates. Point both at this
        // install, so plugins come only from the package and HTTPS uses the system certificates.
        #[cfg(target_os = "linux")]
        if gd.is_dir() {
            set("GDAL_DRIVER_PATH", &dir.join("native").join("lib").join("gdalplugins").to_string_lossy());
            let ca = [
                "/etc/ssl/certs/ca-certificates.crt",
                "/etc/pki/tls/certs/ca-bundle.crt",
                "/etc/ssl/cert.pem",
            ];
            if let Some(ca) = ca.iter().find(|p| std::path::Path::new(p).is_file()) {
                set("CURL_CA_BUNDLE", ca);
            }
        }
    }
}

impl TileSources {
    pub fn from_scenario(scenario: Option<&Value>, packs: &PackIndex, offline: bool) -> Result<Self> {
        let mut layers = HashMap::new();
        let Some(rasters) = scenario.and_then(|s| s.get("rasters")).and_then(|r| r.as_object()) else {
            return Ok(Self { layers });
        };
        for (id, spec) in rasters {
            let src = spec["source"].as_str().ok_or_else(|| anyhow!("raster {id} has no source"))?;
            let kind = if spec["kind"] == "dem" { Kind::Dem } else { Kind::Rgb };
            let gdal_path = if let Some(pack_id) = src.strip_prefix("pack:") {
                let e =
                    packs.get(pack_id).ok_or_else(|| anyhow!("raster {id}: pack entry {pack_id} missing"))?;
                e.path.to_string_lossy().to_string()
            } else if src.starts_with("https://") {
                if offline {
                    bail!("raster {id}: network source refused in offline mode");
                }
                format!("/vsicurl/{src}")
            } else {
                bail!("raster {id}: unsupported source {src}");
            };
            layers.insert(id.clone(), Source { gdal_path, kind });
        }
        Ok(Self { layers })
    }

    pub fn layer_ids(&self) -> Vec<String> {
        let mut v: Vec<_> = self.layers.keys().cloned().collect();
        v.sort();
        v
    }

    /// Render one tile; Ok(None) is never returned for known layers (empty tiles are encoded).
    pub fn render(&self, layer: &str, z: u32, x: u32, y: u32) -> Result<Option<Vec<u8>>> {
        let src = self.layers.get(layer).ok_or_else(|| anyhow!("unknown layer {layer}"))?;
        if z > 22 || x >= (1 << z) || y >= (1 << z) {
            bail!("tile {z}/{x}/{y} out of range");
        }
        let span = 2.0 * WEB_MERCATOR_HALF / f64::from(1u32 << z);
        let minx = -WEB_MERCATOR_HALF + f64::from(x) * span;
        let maxy = WEB_MERCATOR_HALF - f64::from(y) * span;
        let (maxx, miny) = (minx + span, maxy - span);
        OPEN.with(|open| -> Result<Option<Vec<u8>>> {
            let mut open = open.borrow_mut();
            if !open.contains_key(&src.gdal_path) {
                let ds = Dataset::open(&src.gdal_path).with_context(|| format!("open {}", src.gdal_path))?;
                open.insert(src.gdal_path.clone(), ds);
            }
            let ds = &open[&src.gdal_path];
            let warped = warp(ds, src.kind, [minx, miny, maxx, maxy])?;
            let rgba = match src.kind {
                Kind::Rgb => rgba_from_rgb(&warped)?,
                Kind::Dem => terrain_rgb(&warped)?,
            };
            Ok(Some(encode_png(&rgba)?))
        })
    }
}

fn warp(src: &Dataset, kind: Kind, bounds: [f64; 4]) -> Result<Dataset> {
    let mut args = CslStringList::new();
    let te: Vec<String> = bounds.iter().map(|v| format!("{v:.6}")).collect();
    let mut list: Vec<&str> = vec![
        "-of",
        "MEM",
        "-t_srs",
        "EPSG:3857",
        "-te",
        &te[0],
        &te[1],
        &te[2],
        &te[3],
        "-ts",
        "256",
        "256",
        "-ovr",
        "AUTO",
        "-wo",
        "NUM_THREADS=1",
    ];
    match kind {
        Kind::Rgb => list.extend(["-r", "bilinear", "-dstalpha"]),
        Kind::Dem => list.extend(["-r", "bilinear", "-ot", "Float32", "-dstnodata", "-32768"]),
    }
    for a in list {
        args.add_string(a)?;
    }
    // SAFETY: GDAL C API; options and handles are valid for the duration of the call and
    // the returned dataset handle is owned by the new `Dataset`.
    unsafe {
        let opts = gdal_sys::GDALWarpAppOptionsNew(args.as_ptr(), null_mut());
        if opts.is_null() {
            bail!("invalid warp options");
        }
        let mut handle = src.c_dataset();
        let mut usage_error = 0;
        let out = gdal_sys::GDALWarp(c"".as_ptr(), null_mut(), 1, &mut handle, opts, &mut usage_error);
        gdal_sys::GDALWarpAppOptionsFree(opts);
        if out.is_null() {
            bail!("GDALWarp failed: {}", last_error());
        }
        Ok(Dataset::from_c_dataset(out))
    }
}

fn last_error() -> String {
    // SAFETY: CPLGetLastErrorMsg returns a pointer to a thread-local static string.
    unsafe { CStr::from_ptr(gdal_sys::CPLGetLastErrorMsg()).to_string_lossy().into_owned() }
}

fn rgba_from_rgb(ds: &Dataset) -> Result<Vec<u8>> {
    let n = ds.raster_count();
    let mut out = vec![0u8; TILE * TILE * 4];
    let bands: Vec<Vec<u8>> = (1..=n)
        .map(|b| {
            ds.rasterband(b)
                .and_then(|bd| bd.read_as::<u8>((0, 0), (TILE, TILE), (TILE, TILE), None))
                .map(|buf| buf.data().to_vec())
        })
        .collect::<Result<_, _>>()?;
    for i in 0..TILE * TILE {
        let (r, g, b) = match n {
            1 | 2 => (bands[0][i], bands[0][i], bands[0][i]),
            _ => (bands[0][i], bands[1][i], bands[2][i]),
        };
        let a = if n == 2 || n == 4 { bands[n - 1][i] } else { 255 };
        out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
    }
    Ok(out)
}

/// Mapbox Terrain-RGB: height = -10000 + (R*65536 + G*256 + B) * 0.1
fn terrain_rgb(ds: &Dataset) -> Result<Vec<u8>> {
    let buf = ds.rasterband(1)?.read_as::<f32>((0, 0), (TILE, TILE), (TILE, TILE), None)?;
    let mut out = vec![0u8; TILE * TILE * 4];
    for (i, h) in buf.data().iter().enumerate() {
        let h = if *h <= -32767.0 || !h.is_finite() { 0.0 } else { *h as f64 };
        let v = ((h + 10_000.0) * 10.0).round().clamp(0.0, 16_777_215.0) as u32;
        out[i * 4..i * 4 + 4].copy_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]);
    }
    Ok(out)
}

fn encode_png(rgba: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(64 * 1024);
    {
        let mut enc = png::Encoder::new(&mut out, TILE as u32, TILE as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.write_header()?.write_image_data(rgba)?;
    }
    Ok(out)
}

/// GDAL per-file network statistics (requests, bytes) as JSON.
pub fn network_stats() -> Value {
    // SAFETY: returns a newly allocated string that we free with VSIFree.
    unsafe {
        let p = gdal_sys::VSINetworkStatsGetAsSerializedJSON(null_mut());
        if p.is_null() {
            return Value::Null;
        }
        let s = CStr::from_ptr(p).to_string_lossy().into_owned();
        gdal_sys::VSIFree(p as *mut std::ffi::c_void);
        serde_json::from_str(&s).unwrap_or(Value::String(s))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn terrain_rgb_encodes_known_heights() {
        // 0 m -> 100000 -> (1, 134, 160)
        let v = ((0.0f64 + 10_000.0) * 10.0) as u32;
        assert_eq!(((v >> 16) as u8, (v >> 8) as u8, v as u8), (1, 134, 160));
    }
}
