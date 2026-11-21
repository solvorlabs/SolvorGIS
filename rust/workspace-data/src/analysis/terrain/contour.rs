//! Contour lines from a DEM at a fixed interval (GDAL's contour generator on the native grid,
//! so no resampling changes the levels). Each line carries its elevation in the DEM's vertical
//! units, the same value in metres when the units are known, and its length in metres (in the
//! DEM's own metric CRS, or the working UTM/LAEA CRS for a geographic DEM).

use std::{collections::BTreeMap, ffi::CString, path::Path, ptr};

use gdal::{
    DriverManager,
    vector::{LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
};
use serde_json::{Map, json};

use super::VerticalUnits;
use crate::{
    analysis::{
        Ctx, JobError, LayerFile, Options, RunOutput,
        io::{self, Working, err},
        raster::{R, Raster},
    },
    crs::Transformer,
    model::{FieldDef, FieldType},
};

pub fn contours(
    input: &LayerFile,
    interval: f64,
    base: f64,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if !(interval.is_finite() && interval > 0.0) {
        return Err(JobError::new("invalid_input", "the contour interval must be a positive number"));
    }
    let r = Raster::open(input)?;
    if r.bands.len() != 1 {
        return Err(JobError::new(
            "invalid_input",
            format!("{} has {} bands; a DEM has one", r.label, r.bands.len()),
        ));
    }
    let units = o.vertical_units.or_else(|| VerticalUnits::parse(&r.bands[0].unit));
    // The window of the grid inside `options.aoi`.
    let src = match o.aoi {
        Some(a) => {
            let b =
                Transformer::new("EPSG:4326", &r.grid.crs, Some(a)).and_then(|t| t.bbox(a)).map_err(err)?;
            let win = crate::analysis::raster::ops::window_for(&r.grid, b)
                .ok_or_else(|| JobError::new("invalid_input", "the chosen area does not overlap the DEM"))?;
            let col0 = ((win.gt[0] - r.grid.gt[0]) / r.grid.gt[1]).round() as i64;
            let row0 = ((win.gt[3] - r.grid.gt[3]) / r.grid.gt[5]).round() as i64;
            std::fs::create_dir_all(&ctx.scratch).map_err(err)?;
            let p = ctx.scratch.join(format!("contour-src-{}.tif", ulid::Ulid::generate()));
            let args = [
                "-srcwin".to_string(),
                col0.to_string(),
                row0.to_string(),
                win.width.to_string(),
                win.height.to_string(),
            ];
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            crate::import::translate(&r.ds, &p, &a).map_err(err)?;
            gdal::Dataset::open(&p).map_err(err)?
        }
        None => gdal::Dataset::open(&r.path).map_err(err)?,
    };
    ctx.stage("tracing contours", None);
    let mem = DriverManager::get_driver_by_name("Memory").map_err(err)?;
    let mut tmp = mem.create_vector_only("").map_err(err)?;
    let srs = src.spatial_ref().map_err(err)?;
    let lyr = tmp
        .create_layer(LayerOptions {
            name: "c",
            srs: Some(&srs),
            ty: OGRwkbGeometryType::wkbLineString,
            options: None,
        })
        .map_err(err)?;
    lyr.create_defn_fields(&[("id", OGRFieldType::OFTInteger), ("elev", OGRFieldType::OFTReal)])
        .map_err(err)?;
    let band = src.rasterband(1).map_err(err)?;
    let opts: Vec<CString> = [
        format!("LEVEL_INTERVAL={interval}"),
        format!("LEVEL_BASE={base}"),
        "ID_FIELD=0".to_string(),
        "ELEV_FIELD=1".to_string(),
    ]
    .into_iter()
    .chain(band.no_data_value().map(|n| format!("NODATA={n}")))
    .map(|s| CString::new(s).expect("no NUL"))
    .collect();
    let mut ptrs: Vec<*mut std::ffi::c_char> = opts.iter().map(|s| s.as_ptr() as *mut _).collect();
    ptrs.push(ptr::null_mut());
    // SAFETY: valid band and layer handles; the option list is NULL-terminated and outlives the call.
    let e = unsafe {
        gdal_sys::GDALContourGenerateEx(
            band.c_rasterband(),
            lyr.c_layer() as *mut _,
            ptrs.as_ptr() as _,
            None,
            ptr::null_mut(),
        )
    };
    if e != gdal_sys::CPLErr::CE_None {
        return Err(JobError::new("internal", format!("contouring failed: {}", crate::import::last_error())));
    }
    ctx.check()?;
    // Lengths in metres: the DEM CRS when metric, otherwise the working CRS of its extent.
    let crs = r.grid.crs.clone();
    let metric = gdal::spatial_ref::SpatialRef::from_definition(&crs)
        .map(|s| s.is_projected() && (s.linear_units() - 1.0).abs() < 1e-9)
        .unwrap_or(false);
    let ext = Transformer::new(&crs, "EPSG:4326", None).and_then(|t| t.bbox(r.grid.extent())).map_err(err)?;
    let working = if metric {
        Working { def: crs.clone(), kind: "native", aoi: ext }
    } else {
        io::working_crs(&[Some(ext)])?
    };
    let to_m =
        if metric { None } else { Some(Transformer::new(&crs, &working.def, Some(ext)).map_err(err)?) };
    let mut fields = vec![
        FieldDef { name: "elev".into(), ty: FieldType::Real },
        FieldDef { name: "length_m".into(), ty: FieldType::Real },
    ];
    if units.is_some() {
        fields.insert(1, FieldDef { name: "elev_m".into(), ty: FieldType::Real });
    }
    let out_working = Working { def: crs.clone(), kind: "native", aoi: ext };
    let mut w = io::Writer::create(out, fields, &out_working, &crs, None)?;
    let mut by_level: BTreeMap<String, (f64, u64)> = BTreeMap::new();
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let lyr = tmp.layer(0).map_err(err)?;
    let mut lyr = lyr;
    for f in lyr.features() {
        let Some(g) = f.geometry() else { continue };
        let elev = f.field_as_double(1).ok().flatten().unwrap_or(f64::NAN);
        let len = match &to_m {
            Some(t) => {
                let wkb = t.wkb(&crate::import::iso_wkb(g).map_err(err)?).map_err(err)?;
                gdal::vector::Geometry::from_wkb(&wkb).map_err(err)?.length()
            }
            None => g.length(),
        };
        lo = lo.min(elev);
        hi = hi.max(elev);
        let e = by_level.entry(format!("{elev}")).or_insert((0.0, 0));
        e.0 += len;
        e.1 += 1;
        let mut props = vec![json!(elev), json!((len * 1000.0).round() / 1000.0)];
        if let Some(u) = units {
            props.insert(1, json!(elev * u.metres()));
        }
        w.write(Some(&g.clone()), &props)?;
    }
    let mut stats = Map::new();
    stats.insert("interval".into(), json!(interval));
    stats.insert("base".into(), json!(base));
    stats.insert("verticalUnits".into(), json!(units));
    stats.insert("lengthCrs".into(), json!(working.def));
    stats.insert("levels".into(), json!(by_level.iter().map(|(k, (len, n))| json!({"elev": k.parse::<f64>().unwrap_or(f64::NAN), "lengthM": (len * 1000.0).round() / 1000.0, "lines": n})).collect::<Vec<_>>()));
    stats.insert("totalLengthM".into(), json!(by_level.values().map(|v| v.0).sum::<f64>()));
    stats.insert(
        "elevationRange".into(),
        json!(if lo.is_finite() { json!([lo, hi]) } else { serde_json::Value::Null }),
    );
    io::vector_output(w, &out_working, stats, vec![])
}
