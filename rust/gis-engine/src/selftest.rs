//! Native toolchain self-test (Phase 0, step 4).

use std::{
    ffi::CString,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    Dataset, DriverManager, Metadata,
    raster::RasterCreationOptions,
    spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef},
    vector::LayerAccess,
};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Serialize)]
pub struct DriverInfo {
    pub name: String,
    pub long_name: String,
    pub raster: bool,
    pub vector: bool,
    pub create: bool,
    pub virtual_io: bool,
}

#[derive(Debug, Serialize)]
pub struct CheckResult {
    pub name: String,
    pub ok: bool,
    pub millis: f64,
    pub detail: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub versions: crate::NativeVersions,
    pub driver_count: usize,
    pub required_drivers_missing: Vec<String>,
    pub drivers: Vec<DriverInfo>,
    pub checks: Vec<CheckResult>,
    pub passed: bool,
}

/// Drivers the release depends on (decision 0002). A missing one fails the self-test.
pub const REQUIRED_DRIVERS: &[&str] = &[
    "GTiff",
    "COG",
    "JP2OpenJPEG",
    "Parquet",
    "GPKG",
    "ESRI Shapefile",
    "KML",
    "LIBKML",
    "GeoJSON",
    "CSV",
    "XLSX",
    "OSM",
    "PMTiles",
    "MVT",
    "MEM",
    "VRT",
    "SQLite",
];

pub fn proj_version() -> (i32, i32, i32) {
    let (mut a, mut b, mut c) = (0, 0, 0);
    // SAFETY: OSRGetPROJVersion only writes three integers.
    unsafe { gdal_sys::OSRGetPROJVersion(&mut a, &mut b, &mut c) };
    (a, b, c)
}

pub fn list_drivers() -> Vec<DriverInfo> {
    let mut out = Vec::new();
    for i in 0..DriverManager::count() {
        let Ok(d) = DriverManager::get_driver(i) else { continue };
        let md = |k: &str| d.metadata_item(k, "").is_some_and(|v| v.eq_ignore_ascii_case("YES"));
        out.push(DriverInfo {
            name: d.short_name(),
            long_name: d.long_name(),
            raster: md("DCAP_RASTER"),
            vector: md("DCAP_VECTOR"),
            create: md("DCAP_CREATE") || md("DCAP_CREATECOPY"),
            virtual_io: md("DCAP_VIRTUALIO"),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn check(name: &str, f: impl FnOnce() -> Result<Value>) -> CheckResult {
    let t = Instant::now();
    let res = f();
    let millis = t.elapsed().as_secs_f64() * 1000.0;
    match res {
        Ok(detail) => CheckResult { name: name.into(), ok: true, millis, detail, error: None },
        Err(e) => CheckResult {
            name: name.into(),
            ok: false,
            millis,
            detail: Value::Null,
            error: Some(format!("{e:#}")),
        },
    }
}

/// Read a numeric field, treating both NULL and *unset* as missing. (`gdal` 0.19's
/// `field_as_double` only checks NULL, so an unset XLSX cell would read as 0.0.)
fn field_f64(f: &gdal::vector::Feature<'_>, name: &str) -> Result<Option<f64>> {
    let idx = f.field_index(name)?;
    // SAFETY: valid feature handle and in-range field index.
    let set = unsafe { gdal_sys::OGR_F_IsFieldSetAndNotNull(f.c_feature(), idx as i32) } != 0;
    Ok(if set { f.field_as_double(idx)? } else { None })
}

fn vector_summary(path: &str, expected_count: Option<u64>) -> Result<Value> {
    let ds = Dataset::open(path).with_context(|| format!("open {path}"))?;
    let driver = ds.driver().short_name();
    let mut layers = Vec::new();
    let mut total = 0u64;
    for mut layer in ds.layers() {
        let n = layer.feature_count();
        total += n;
        let first = layer.features().next().and_then(|f| f.geometry().map(|g| g.geometry_name()));
        let srs = layer.spatial_ref().and_then(|s| s.auth_code().ok().map(|c| format!("EPSG:{c}")));
        layers.push(json!({"name": layer.name(), "features": n, "first_geometry": first, "crs": srs}));
    }
    if let Some(exp) = expected_count
        && total != exp
    {
        bail!("expected {exp} features, decoded {total}");
    }
    Ok(json!({"driver": driver, "features": total, "layers": layers}))
}

fn raster_summary(path: &str) -> Result<(Dataset, Value)> {
    let ds = Dataset::open(path).with_context(|| format!("open {path}"))?;
    let (w, h) = ds.raster_size();
    let gt = ds.geo_transform()?;
    let srs = ds.spatial_ref()?;
    let epsg = srs.auth_code().ok();
    let band = ds.rasterband(1)?;
    let layout = ds.metadata_item("LAYOUT", "IMAGE_STRUCTURE");
    let detail = json!({
        "driver": ds.driver().short_name(), "size": [w, h], "bands": ds.raster_count(),
        "geotransform": gt, "epsg": epsg, "band1_type": format!("{:?}", band.band_type()),
        "nodata": band.no_data_value(), "layout": layout,
        "compression": ds.metadata_item("COMPRESSION", "IMAGE_STRUCTURE"),
    });
    Ok((ds, detail))
}

fn expect_eq(name: &str, got: &Value, exp: &Value) -> Result<()> {
    if got != exp {
        bail!("{name}: expected {exp}, got {got}");
    }
    Ok(())
}

fn manifest_expected(manifest: &Value, rel: &str) -> Value {
    manifest["fixtures"]
        .as_array()
        .and_then(|a| a.iter().find(|f| f["path"] == rel))
        .map(|f| f["expected"].clone())
        .unwrap_or(Value::Null)
}

/// Run all checks against the fixture directory (repository `fixtures/`).
pub fn run(fixtures: &Path, crs_grid_dir: Option<&Path>, scratch: &Path) -> Result<Report> {
    std::fs::create_dir_all(scratch)?;
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(fixtures.join("manifest.json")).context("read fixtures/manifest.json")?,
    )?;
    let p = |rel: &str| fixtures.join(rel).to_string_lossy().replace('\\', "/");
    let drivers = list_drivers();
    let missing: Vec<String> = REQUIRED_DRIVERS
        .iter()
        .filter(|r| !drivers.iter().any(|d| d.name == **r))
        .map(|s| s.to_string())
        .collect();

    let mut checks = Vec::new();

    checks.push(check("jpeg2000_sentinel2_l1c_b01", || {
        let (ds, mut detail) = raster_summary(&p("large/data/T31UET_20250404T104641_B01.jp2"))?;
        if ds.driver().short_name() != "JP2OpenJPEG" {
            bail!("decoded by {} instead of JP2OpenJPEG", ds.driver().short_name());
        }
        let band = ds.rasterband(1)?;
        let (w, h) = ds.raster_size();
        let buf = band.read_as::<u16>((0, 0), (w, h), (w, h), None)?;
        let data = buf.data();
        let sum: u64 = data.iter().map(|v| *v as u64).sum();
        let nonzero = data.iter().filter(|v| **v != 0).count();
        detail["full_decode_mean_dn"] = json!(sum as f64 / data.len() as f64);
        detail["nonzero_pixels"] = json!(nonzero);
        expect_eq("size", &detail["size"], &json!([1830, 1830]))?;
        expect_eq("epsg", &detail["epsg"], &json!(32631))?;
        Ok(detail)
    }));

    checks.push(check("cog_sentinel2_clip", || {
        let rel = "small/raster/s2_firenze_2025-06-13.tif";
        let (ds, detail) = raster_summary(&p(rel))?;
        let exp = manifest_expected(&manifest, rel);
        expect_eq("layout", &detail["layout"], &json!("COG"))?;
        expect_eq("size", &detail["size"], &exp["size"])?;
        let mut px = Vec::new();
        for b in 1..=ds.raster_count() {
            let v = ds.rasterband(b)?.read_as::<u16>((100, 100), (1, 1), (1, 1), None)?;
            px.push(v.data()[0]);
        }
        expect_eq("pixel_100_100", &json!(px), &exp["pixel_100_100"])?;
        Ok(detail)
    }));

    checks.push(check("cog_copernicus_dem_full_tile", || {
        let (ds, mut detail) = raster_summary(&p("large/data/Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif"))?;
        expect_eq("layout", &detail["layout"], &json!("COG"))?;
        let ov = ds.rasterband(1)?.overview_count()?;
        detail["overviews"] = json!(ov);
        Ok(detail)
    }));

    checks.push(check("geoparquet_overture_buildings", || {
        let rel = "small/vector/overture_buildings_delft.parquet";
        let exp = manifest_expected(&manifest, rel);
        let mut d = vector_summary(&p(rel), exp["num_rows"].as_u64())?;
        let ds = Dataset::open(p(rel))?;
        let layer = ds.layer(0)?;
        d["geometry_type"] = json!(gdal::vector::geometry_type_to_name(layer.defn().geometry_type()));
        d["fields"] = json!(layer.defn().fields().map(|f| f.name()).collect::<Vec<_>>());
        if d["driver"] != "Parquet" {
            bail!("decoded by {} instead of Parquet", d["driver"]);
        }
        Ok(d)
    }));

    checks.push(check("xlsx_coordinate_workbook", || {
        let rel = "small/table/coordinates.xlsx";
        let ds = Dataset::open(p(rel))?;
        let mut layer = ds.layer_by_name("places")?;
        let mut rows = Vec::new();
        for f in layer.features() {
            let name = f.field_as_string(f.field_index("name")?)?.unwrap_or_default();
            let lat = field_f64(&f, "latitude")?;
            let lon = field_f64(&f, "longitude")?;
            rows.push(json!({"name": name, "lat": lat, "lon": lon}));
        }
        let valid = rows.iter().filter(|r| !r["lat"].is_null() && !r["lon"].is_null()).count();
        expect_eq("rows", &json!(rows.len()), &json!(5))?;
        expect_eq("valid", &json!(valid), &json!(4))?;
        Ok(json!({"driver": ds.driver().short_name(), "rows": rows}))
    }));

    checks.push(check("csv_coordinates_as_points", || {
        let rel = "small/table/coordinates.csv";
        let ds = gdal::Dataset::open_ex(
            p(rel),
            gdal::DatasetOptions {
                open_options: Some(&[
                    "X_POSSIBLE_NAMES=longitude",
                    "Y_POSSIBLE_NAMES=latitude",
                    "KEEP_GEOM_COLUMNS=NO",
                ]),
                ..Default::default()
            },
        )?;
        let mut layer = ds.layer(0)?;
        let pts: Vec<_> = layer
            .features()
            .filter_map(|f| f.geometry().map(|g| g.get_point(0)))
            .filter(|(x, y, _)| x.is_finite() && y.is_finite() && *x != 0.0 && *y != 0.0)
            .collect();
        expect_eq("points", &json!(pts.len()), &json!(4))?;
        Ok(json!({"driver": ds.driver().short_name(), "point_rows": pts.len()}))
    }));

    checks.push(check("zipped_shapefile_natural_earth", || {
        let rel = "small/vector/ne_110m_admin_0_countries.zip";
        let exp = manifest_expected(&manifest, rel);
        vector_summary(&format!("/vsizip/{}", p(rel)), exp["feature_count"].as_u64())
    }));

    checks.push(check("kml", || vector_summary(&p("small/vector/places.kml"), Some(4))));
    checks.push(check("kmz", || vector_summary(&p("small/vector/places.kmz"), Some(4))));

    checks.push(check("geopackage_delft", || {
        let rel = "small/vector/delft.gpkg";
        let exp = manifest_expected(&manifest, rel);
        let d = vector_summary(&p(rel), None)?;
        for l in d["layers"].as_array().unwrap() {
            let name = l["name"].as_str().unwrap();
            expect_eq(name, &l["features"], &exp["layer_feature_counts"][name])?;
        }
        Ok(d)
    }));

    checks.push(check("geojson_geometry_cases", || {
        let rel = "small/vector/geometry_cases.geojson";
        let exp = manifest_expected(&manifest, rel);
        let ds = Dataset::open(p(rel))?;
        let mut layer = ds.layer(0)?;
        let mut invalid = Vec::new();
        let mut n = 0;
        for f in layer.features() {
            n += 1;
            if let Some(g) = f.geometry()
                && !g.is_empty()
                && !g.is_valid()
            {
                invalid.push(f.fid().unwrap_or_default().to_string());
            }
        }
        expect_eq("count", &json!(n), &exp["feature_count"])?;
        expect_eq("invalid_fids (GEOS)", &json!(invalid), &exp["invalid_fids"])?;
        Ok(json!({"features": n, "invalid_fids": invalid, "validity_engine": "GEOS via OGR_G_IsValid"}))
    }));

    checks.push(check("osm_pbf", || {
        let rel = "small/osm/delft.osm.pbf";
        let ds = Dataset::open(p(rel))?;
        let names: Vec<String> = ds.layers().map(|l| l.name()).collect();
        Ok(json!({"driver": ds.driver().short_name(), "layers": names}))
    }));

    checks.push(check("pmtiles_gdal_built_and_upstream", || {
        let a = vector_summary(&p("small/tiles/delft.pmtiles"), None)?;
        let b = vector_summary(&p("large/data/firenze.pmtiles"), None)?;
        Ok(json!({"delft": a, "firenze": b}))
    }));

    checks.push(check("georeferenced_raster_roundtrip", || {
        roundtrip(&p("small/raster/dem_firenze_fiesole.tif"), scratch)
    }));

    checks.push(check("nodata_scale_offset", || {
        let ds = Dataset::open(p("small/raster/nodata_scale_offset.tif"))?;
        let b = ds.rasterband(1)?;
        let nd = b.no_data_value();
        let scale = b.scale();
        let offset = b.offset();
        let row = b.read_as::<i16>((0, 0), (4, 1), (4, 1), None)?;
        let scaled: Vec<Value> = row
            .data()
            .iter()
            .map(|v| {
                if Some(*v as f64) == nd {
                    Value::Null
                } else {
                    json!(*v as f64 * scale.unwrap() + offset.unwrap())
                }
            })
            .collect();
        expect_eq("scaled_row0", &json!(scaled), &json!([-1.0, 0.0, 1.0, null]))?;
        Ok(json!({"nodata": nd, "scale": scale, "offset": offset, "scaled_row0": scaled}))
    }));

    checks.push(check("offline_crs_grid_rdnaptrans2018", || crs_grid_check(crs_grid_dir)));

    let passed = missing.is_empty() && checks.iter().all(|c| c.ok);
    Ok(Report {
        versions: crate::native_versions(),
        driver_count: drivers.len(),
        required_drivers_missing: missing,
        drivers,
        checks,
        passed,
    })
}

fn roundtrip(src: &str, scratch: &Path) -> Result<Value> {
    let ds = Dataset::open(src)?;
    let mut results = Vec::new();
    for (driver, ext, opts) in [
        ("GTiff", "tif", vec!["COMPRESS=DEFLATE", "TILED=YES"]),
        ("COG", "cog.tif", vec!["COMPRESS=ZSTD"]),
        ("GPKG", "gpkg", vec![]),
    ] {
        let out = scratch.join(format!("roundtrip.{ext}"));
        let _ = std::fs::remove_file(&out);
        let drv = DriverManager::get_driver_by_name(driver)?;
        let co = RasterCreationOptions::from_iter(opts);
        let copy = ds.create_copy(&drv, &out, &co)?;
        drop(copy);
        let back = Dataset::open(&out)?;
        let (ga, gb) = (back.geo_transform()?, ds.geo_transform()?);
        let tol = gb[1].abs() * 1e-6;
        let same_gt = ga.iter().zip(gb.iter()).all(|(a, b)| (a - b).abs() <= tol);
        let max_gt_diff = ga.iter().zip(gb.iter()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        let same_crs = back.spatial_ref()?.to_wkt()? == ds.spatial_ref()?.to_wkt()?
            || back.spatial_ref()?.auth_code().ok() == ds.spatial_ref()?.auth_code().ok();
        let (w, h) = ds.raster_size();
        let a = ds.rasterband(1)?.read_as::<f32>((0, 0), (w, h), (w, h), None)?;
        let b = back.rasterband(1)?.read_as::<f32>((0, 0), (w, h), (w, h), None)?;
        let identical = a.data() == b.data();
        if !(same_gt && same_crs && identical) {
            bail!(
                "{driver}: geotransform {same_gt} (max diff {max_gt_diff:e}; {ga:?} vs {gb:?}), crs {same_crs}, values {identical}"
            );
        }
        results.push(json!({"driver": driver, "geotransform_within_1e-6_px": same_gt, "max_geotransform_diff": max_gt_diff,
            "crs": same_crs, "values_identical": identical}));
    }
    Ok(json!(results))
}

/// RD origin (Amersfoort): ETRS89 52.155172897 N, 5.387203658 E -> RD New (155000, 463000).
pub const RD_ORIGIN_ETRS89: (f64, f64) = (5.387_203_658, 52.155_172_897);

/// Transform the RD origin in *this* process with PROJ networking off and the given
/// extra grid directory (if any) prepended to the PROJ search path.
pub fn crs_probe(grid_dir: Option<&Path>) -> Result<(f64, f64)> {
    gdal::config::set_config_option("PROJ_NETWORK", "OFF")?;
    let base = default_proj_data()?;
    let mut paths: Vec<&Path> = Vec::new();
    if let Some(g) = grid_dir {
        paths.push(g);
    }
    paths.push(base.as_path());
    set_proj_search_paths(&paths)?;
    let mut src = SpatialRef::from_epsg(4258)?; // ETRS89
    let mut dst = SpatialRef::from_epsg(28992)?; // RD New
    src.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    dst.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let ct = CoordTransform::new(&src, &dst)?;
    let mut x = [RD_ORIGIN_ETRS89.0];
    let mut y = [RD_ORIGIN_ETRS89.1];
    let mut z = [0.0_f64];
    ct.transform_coords(&mut x, &mut y, &mut z)?;
    Ok((x[0], y[0]))
}

/// Run `crs_probe` in two fresh child processes (GDAL caches coordinate operations
/// per process): once without and once with the offline grid pack on the search path.
fn crs_grid_check(grid_dir: Option<&Path>) -> Result<Value> {
    let grid_dir = grid_dir.ok_or_else(|| anyhow!("no CRS grid directory supplied"))?;
    if !grid_dir.join("nl_nsgi_rdtrans2018.tif").exists() {
        bail!("nl_nsgi_rdtrans2018.tif not found in {}", grid_dir.display());
    }
    let exe = std::env::current_exe()?;
    let probe = |arg: &str| -> Result<(f64, f64)> {
        let out = std::process::Command::new(&exe).args(["--crs-probe", arg]).output()?;
        if !out.status.success() {
            bail!("crs probe failed: {}", String::from_utf8_lossy(&out.stderr));
        }
        let v: Value = serde_json::from_slice(&out.stdout)?;
        Ok((v["x"].as_f64().unwrap_or(f64::NAN), v["y"].as_f64().unwrap_or(f64::NAN)))
    };
    let without = probe("none")?;
    let with = probe(&grid_dir.to_string_lossy())?;
    let err = |p: (f64, f64)| ((p.0 - 155_000.0).powi(2) + (p.1 - 463_000.0).powi(2)).sqrt();
    let (e_without, e_with) = (err(without), err(with));
    if e_with > 0.005 {
        bail!("grid transform error {e_with:.4} m exceeds 5 mm (without grid {e_without:.3} m)");
    }
    Ok(json!({
        "reference": "RD origin, Amersfoort: ETRS89 (52.155172897, 5.387203658) -> RD New (155000, 463000)",
        "proj_network": "OFF",
        "without_grid": {"x": without.0, "y": without.1, "error_m": e_without,
                         "operation": "falls back to Amersfoort to ETRS89 (8), 0.25 m Helmert"},
        "with_grid": {"x": with.0, "y": with.1, "error_m": e_with,
                      "operation": "Amersfoort to ETRS89 (9), hgridshift nl_nsgi_rdtrans2018.tif"},
    }))
}

fn default_proj_data() -> Result<PathBuf> {
    std::env::var_os("PROJ_DATA")
        .or_else(|| std::env::var_os("PROJ_LIB"))
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("PROJ_DATA is not set"))
}

fn set_proj_search_paths(paths: &[&Path]) -> Result<()> {
    let owned: Vec<CString> =
        paths.iter().map(|p| CString::new(p.to_string_lossy().as_bytes()).unwrap()).collect();
    let mut ptrs: Vec<*const std::ffi::c_char> = owned.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // SAFETY: null-terminated array of valid C strings that outlive the call; PROJ copies them.
    unsafe { gdal_sys::OSRSetPROJSearchPaths(ptrs.as_ptr()) };
    Ok(())
}
