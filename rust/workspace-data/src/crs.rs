//! CRS identification and transformation with an explicit, recorded PROJ pipeline.
//!
//! `Transformer::new` asks PROJ for the best coordinate operation between two CRS (for the
//! area of interest) via `proj_create_crs_to_crs_from_pj(..., ONLY_BEST=YES)`, normalised to
//! longitude/easting-first axis order. The pipeline definition and accuracy are kept so lineage
//! can record exactly which operation produced the coordinates.

use std::{
    ffi::{CStr, CString, c_char, c_double, c_int, c_void},
    ptr,
};

use anyhow::{Result, anyhow, bail};
use gdal::spatial_ref::SpatialRef;
use serde::Serialize;

use crate::{geom::map_coords, model::DatasetRecord};

#[repr(C)]
#[derive(Clone, Copy)]
struct PjProjInfo {
    id: *const c_char,
    description: *const c_char,
    definition: *const c_char,
    has_inverse: c_int,
    accuracy: c_double,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PjCoord {
    v: [c_double; 4],
}

type Ctx = c_void;
type Pj = c_void;

unsafe extern "C" {
    fn proj_context_create() -> *mut Ctx;
    fn proj_context_destroy(ctx: *mut Ctx) -> *mut Ctx;
    fn proj_context_set_search_paths(ctx: *mut Ctx, count: c_int, paths: *const *const c_char);
    fn proj_context_errno(ctx: *mut Ctx) -> c_int;
    fn proj_context_errno_string(ctx: *mut Ctx, err: c_int) -> *const c_char;
    fn proj_create(ctx: *mut Ctx, definition: *const c_char) -> *mut Pj;
    fn proj_create_operation_factory_context(ctx: *mut Ctx, authority: *const c_char) -> *mut c_void;
    fn proj_operation_factory_context_destroy(f: *mut c_void);
    fn proj_operation_factory_context_set_area_of_interest(
        ctx: *mut Ctx,
        f: *mut c_void,
        west: c_double,
        south: c_double,
        east: c_double,
        north: c_double,
    );
    fn proj_operation_factory_context_set_spatial_criterion(ctx: *mut Ctx, f: *mut c_void, criterion: c_int);
    fn proj_operation_factory_context_set_grid_availability_use(ctx: *mut Ctx, f: *mut c_void, use_: c_int);
    fn proj_create_operations(
        ctx: *mut Ctx,
        source: *const Pj,
        target: *const Pj,
        f: *const c_void,
    ) -> *mut c_void;
    fn proj_list_get_count(list: *const c_void) -> c_int;
    fn proj_list_get(ctx: *mut Ctx, list: *const c_void, index: c_int) -> *mut Pj;
    fn proj_list_destroy(list: *mut c_void);
    fn proj_normalize_for_visualization(ctx: *mut Ctx, obj: *const Pj) -> *mut Pj;
    fn proj_pj_info(p: *mut Pj) -> PjProjInfo;
    fn proj_trans(p: *mut Pj, direction: c_int, coord: PjCoord) -> PjCoord;
    fn proj_destroy(p: *mut Pj) -> *mut Pj;
    fn proj_errno(p: *const Pj) -> c_int;
    fn proj_errno_reset(p: *const Pj) -> c_int;
}

const PJ_FWD: c_int = 1;

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        // SAFETY: PROJ returns NUL-terminated strings owned by the object.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// The PROJ data search paths GDAL uses (so both libraries read the same proj.db and grids).
fn gdal_proj_paths() -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: returns a NULL-terminated, newly allocated string list (or NULL).
    unsafe {
        let list = gdal_sys::OSRGetPROJSearchPaths();
        if !list.is_null() {
            let mut i = 0;
            loop {
                let p = *list.add(i);
                if p.is_null() {
                    break;
                }
                out.push(cstr(p));
                i += 1;
            }
            gdal_sys::CSLDestroy(list);
        }
    }
    if out.is_empty()
        && let Ok(p) = std::env::var("PROJ_DATA").or_else(|_| std::env::var("PROJ_LIB"))
    {
        out.push(p);
    }
    out
}

/// Description of the chosen coordinate operation (recorded in lineage).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OperationInfo {
    pub source: String,
    pub target: String,
    pub description: String,
    /// PROJ pipeline definition actually used.
    pub pipeline: String,
    /// Accuracy in metres (None when PROJ does not know it).
    pub accuracy_m: Option<f64>,
    pub proj_version: String,
}

pub struct Transformer {
    ctx: *mut Ctx,
    pj: *mut Pj,
    pub info: OperationInfo,
    identity: bool,
}

// SAFETY: a Transformer owns its own PROJ context and is never shared between threads at once.
unsafe impl Send for Transformer {}

impl Drop for Transformer {
    fn drop(&mut self) {
        // SAFETY: handles were created by this object and are destroyed exactly once.
        unsafe {
            if !self.pj.is_null() {
                proj_destroy(self.pj);
            }
            proj_context_destroy(self.ctx);
        }
    }
}

/// A CRS given as "EPSG:n" or a WKT/PROJJSON definition.
pub fn crs_definition(rec: &DatasetRecord) -> String {
    match rec.epsg {
        Some(c) => format!("EPSG:{c}"),
        None => rec.crs_wkt.clone(),
    }
}

impl Transformer {
    /// Best operation from `src` to `dst` for the area `aoi` ([w, s, e, n] in degrees).
    pub fn new(src: &str, dst: &str, aoi: Option<[f64; 4]>) -> Result<Self> {
        if src.trim().is_empty() || dst.trim().is_empty() {
            bail!("the layer has no coordinate reference system; choose one first");
        }
        // SAFETY: straightforward PROJ C API usage; every created handle is released below or
        // owned by the returned Transformer.
        unsafe {
            let ctx = proj_context_create();
            let paths: Vec<CString> =
                gdal_proj_paths().into_iter().filter_map(|p| CString::new(p).ok()).collect();
            if !paths.is_empty() {
                let ptrs: Vec<*const c_char> = paths.iter().map(|p| p.as_ptr()).collect();
                proj_context_set_search_paths(ctx, ptrs.len() as c_int, ptrs.as_ptr());
            }
            let err = |what: &str| {
                let e = proj_context_errno(ctx);
                anyhow!("{what}: {}", cstr(proj_context_errno_string(ctx, e)))
            };
            let s = CString::new(src)?;
            let d = CString::new(dst)?;
            let ps = proj_create(ctx, s.as_ptr());
            if ps.is_null() {
                let e = err(&format!("unknown source CRS {}", short(src)));
                proj_context_destroy(ctx);
                return Err(e);
            }
            let pd = proj_create(ctx, d.as_ptr());
            if pd.is_null() {
                let e = err(&format!("unknown target CRS {}", short(dst)));
                proj_destroy(ps);
                proj_context_destroy(ctx);
                return Err(e);
            }
            // Candidate operations sorted best-first by PROJ; discard those needing grids that are
            // not installed (offline), and restrict to the area of interest when known.
            let fac = proj_create_operation_factory_context(ctx, ptr::null());
            if let Some(b) = aoi {
                proj_operation_factory_context_set_area_of_interest(ctx, fac, b[0], b[1], b[2], b[3]);
                proj_operation_factory_context_set_spatial_criterion(ctx, fac, 1); // partial intersection
            }
            proj_operation_factory_context_set_grid_availability_use(ctx, fac, 1); // discard if grid missing
            let list = proj_create_operations(ctx, ps, pd, fac);
            proj_operation_factory_context_destroy(fac);
            proj_destroy(ps);
            proj_destroy(pd);
            let op = if list.is_null() || proj_list_get_count(list) == 0 {
                ptr::null_mut()
            } else {
                proj_list_get(ctx, list, 0)
            };
            if !list.is_null() {
                proj_list_destroy(list);
            }
            if op.is_null() {
                let e = err(&format!("no coordinate operation from {} to {}", short(src), short(dst)));
                proj_context_destroy(ctx);
                return Err(e);
            }
            let norm = proj_normalize_for_visualization(ctx, op);
            proj_destroy(op);
            if norm.is_null() {
                let e = err("could not normalise axis order");
                proj_context_destroy(ctx);
                return Err(e);
            }
            let i = proj_pj_info(norm);
            let (pa, pb, pc) = crate::proj_version();
            let info = OperationInfo {
                source: short(src),
                target: short(dst),
                description: cstr(i.description),
                pipeline: cstr(i.definition),
                accuracy_m: (i.accuracy >= 0.0).then_some(i.accuracy),
                proj_version: format!("{pa}.{pb}.{pc}"),
            };
            let identity = src == dst;
            Ok(Self { ctx, pj: norm, info, identity })
        }
    }

    pub fn point(&self, x: f64, y: f64) -> Result<(f64, f64)> {
        if self.identity {
            return Ok((x, y));
        }
        // SAFETY: valid PJ handle; PJ_COORD is four doubles.
        unsafe {
            proj_errno_reset(self.pj);
            let r = proj_trans(self.pj, PJ_FWD, PjCoord { v: [x, y, 0.0, f64::INFINITY] });
            if proj_errno(self.pj) != 0 || !r.v[0].is_finite() || !r.v[1].is_finite() {
                bail!(
                    "coordinate ({x}, {y}) is outside the valid area of {} → {}",
                    self.info.source,
                    self.info.target
                );
            }
            Ok((r.v[0], r.v[1]))
        }
    }

    pub fn wkb(&self, wkb: &[u8]) -> Result<Vec<u8>> {
        if self.identity {
            return Ok(wkb.to_vec());
        }
        map_coords(wkb, &mut |c| {
            let (x, y) = self.point(c[0], c[1])?;
            c[0] = x;
            c[1] = y;
            Ok(())
        })
    }

    /// Transform a rectangle (densified edges) and return its bounding box.
    pub fn bbox(&self, b: [f64; 4]) -> Result<[f64; 4]> {
        let mut out = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        let n = 20;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            for (x, y) in [
                (b[0] + (b[2] - b[0]) * t, b[1]),
                (b[0] + (b[2] - b[0]) * t, b[3]),
                (b[0], b[1] + (b[3] - b[1]) * t),
                (b[2], b[1] + (b[3] - b[1]) * t),
            ] {
                if let Ok((px, py)) = self.point(x, y) {
                    out = [out[0].min(px), out[1].min(py), out[2].max(px), out[3].max(py)];
                }
            }
        }
        if !out[0].is_finite() {
            bail!("extent cannot be transformed");
        }
        Ok(out)
    }
}

fn short(def: &str) -> String {
    if def.len() > 60 {
        format!("{}…", &def[..def.char_indices().nth(57).map(|c| c.0).unwrap_or(def.len())])
    } else {
        def.to_string()
    }
}

/// Dataset extent ([minx, miny, maxx, maxy] in its CRS) → [w, s, e, n] in EPSG:4326.
pub fn bbox_to_wgs84(rec: &DatasetRecord, extent: [f64; 4]) -> Result<[f64; 4]> {
    let src = crs_definition(rec);
    if rec.epsg == Some(4326) || src.is_empty() {
        return Ok(extent);
    }
    let t = Transformer::new(&src, "EPSG:4326", None)?;
    let b = t.bbox(extent)?;
    Ok([b[0].max(-180.0), b[1].max(-90.0), b[2].min(180.0), b[3].min(90.0)])
}

/// Result of identifying a CRS.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CrsInfo {
    pub epsg: Option<i32>,
    pub name: String,
    pub wkt: String,
    /// How the EPSG code was found: "authority" (declared in the source), "match" (equivalent
    /// definition found in the EPSG database, with confidence), or "none".
    pub method: String,
    pub confidence: Option<i32>,
}

/// Identify a spatial reference: declared authority first, then an EPSG database match at
/// ≥ 90 % confidence. Never guesses from coordinate ranges.
pub fn identify(srs: &SpatialRef) -> CrsInfo {
    let wkt = srs.to_wkt().unwrap_or_default();
    let name = srs.name().unwrap_or_default();
    if let (Some(auth), Ok(code)) = (srs.auth_name(), srs.auth_code())
        && auth.eq_ignore_ascii_case("EPSG")
    {
        return CrsInfo { epsg: Some(code), name, wkt, method: "authority".into(), confidence: Some(100) };
    }
    // SAFETY: OSRFindMatches returns an array of owned SRS handles and confidences.
    unsafe {
        let mut n: c_int = 0;
        let mut conf: *mut c_int = ptr::null_mut();
        let list = gdal_sys::OSRFindMatches(srs.to_c_hsrs(), ptr::null_mut(), &mut n, &mut conf);
        let mut best: Option<(i32, i32)> = None;
        if !list.is_null() {
            for i in 0..n as usize {
                let h = *list.add(i);
                let c = *conf.add(i);
                let auth = cstr(gdal_sys::OSRGetAuthorityName(h, ptr::null()));
                let code = cstr(gdal_sys::OSRGetAuthorityCode(h, ptr::null()));
                if auth.eq_ignore_ascii_case("EPSG")
                    && let Ok(code) = code.parse::<i32>()
                    && c >= 90
                    && best.is_none_or(|b| c > b.1)
                {
                    best = Some((code, c));
                }
            }
            gdal_sys::OSRFreeSRSArray(list);
            gdal_sys::VSIFree(conf as *mut c_void);
        }
        if let Some((code, c)) = best {
            return CrsInfo { epsg: Some(code), name, wkt, method: "match".into(), confidence: Some(c) };
        }
    }
    CrsInfo { epsg: None, name, wkt, method: "none".into(), confidence: None }
}

/// CRS from user input: "EPSG:28992", "28992" or a WKT definition.
pub fn parse_user_crs(s: &str) -> Result<CrsInfo> {
    let t = s.trim();
    let code = t.strip_prefix("EPSG:").or_else(|| t.strip_prefix("epsg:")).unwrap_or(t);
    let srs = if let Ok(c) = code.parse::<u32>() {
        SpatialRef::from_epsg(c)
            .map_err(|_| anyhow!("EPSG:{c} is not a known coordinate reference system"))?
    } else {
        SpatialRef::from_definition(t)
            .map_err(|_| anyhow!("'{}' is not a recognised CRS definition", short(t)))?
    };
    Ok(identify(&srs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rd_new_to_wgs84_uses_a_recorded_pipeline() {
        // Amersfoort base point of RD New.
        let t = Transformer::new("EPSG:28992", "EPSG:4326", Some([3.2, 50.7, 7.3, 53.6])).unwrap();
        let (lon, lat) = t.point(155_000.0, 463_000.0).unwrap();
        assert!((lon - 5.387_2).abs() < 1e-3 && (lat - 52.155_2).abs() < 1e-3, "{lon} {lat}");
        assert!(t.info.pipeline.contains("proj=pipeline"), "{}", t.info.pipeline);
        assert!(!t.info.description.is_empty());
    }

    #[test]
    fn identifies_declared_and_matched_crs() {
        let s = SpatialRef::from_epsg(28992).unwrap();
        assert_eq!(identify(&s).epsg, Some(28992));
        assert!(parse_user_crs("EPSG:999999").is_err());
        assert_eq!(parse_user_crs("3857").unwrap().epsg, Some(3857));
    }
}
