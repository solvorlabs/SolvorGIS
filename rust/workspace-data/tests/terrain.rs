//! Terrain and hydrology against independent answers (TERRAIN-01..03): an analytic plane, GDAL's
//! own `gdaldem` on a real DEM, and the recorded GRASS r.watershed results on the synthetic valley.

use std::path::{Path, PathBuf};

use gdal::{
    Dataset, DriverManager, Metadata,
    raster::{Buffer, GdalDataType},
    spatial_ref::SpatialRef,
    vector::LayerAccess,
};
use serde_json::{Map, Value, json};
use solvor_workspace_data::{
    analysis::{
        AnalysisSpec, Ctx, JobError, LayerFile, RunOutput, WorkerJob,
        raster::{Grid, OutType, RasterWriter},
        run,
    },
    terrain::{self, ElevationSource, Interpolation, ProfileRequest},
};

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/small/raster");

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solvor-terrain-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A Float32 DEM in EPSG:32632 with 10 m cells from (600000, top).
fn dem(dir: &Path, name: &str, w: usize, h: usize, unit: &str, f: impl Fn(usize, usize) -> f64) -> LayerFile {
    let path = dir.join(format!("{name}.tif"));
    let drv = DriverManager::get_driver_by_name("GTiff").unwrap();
    let mut ds = drv.create_with_band_type::<f32, _>(&path, w, h, 1).unwrap();
    ds.set_geo_transform(&[600_000.0, 10.0, 0.0, 4_850_000.0, 0.0, -10.0]).unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(32632).unwrap()).unwrap();
    let mut b = ds.rasterband(1).unwrap();
    b.set_no_data_value(Some(-9999.0)).unwrap();
    if !unit.is_empty() {
        let u = std::ffi::CString::new(unit).unwrap();
        // SAFETY: valid band handle and string.
        unsafe { gdal_sys::GDALSetRasterUnitType(b.c_rasterband(), u.as_ptr()) };
    }
    let data: Vec<f32> =
        (0..h).flat_map(|r| (0..w).map(move |c| (r, c))).map(|(r, c)| f(r, c) as f32).collect();
    let mut buf = Buffer::new((w, h), data);
    b.write((0, 0), (w, h), &mut buf).unwrap();
    drop(ds);
    LayerFile { path, layer: "raster".into(), label: name.into() }
}

#[allow(clippy::result_large_err)]
fn go(dir: &Path, v: Value, input: &LayerFile) -> Result<RunOutput, JobError> {
    let spec: AnalysisSpec = serde_json::from_value(v).unwrap();
    let job = WorkerJob {
        resources: Default::default(),
        spec,
        inputs: [("input".to_string(), input.clone())].into(),
        output_dir: dir.join(format!("out-{}", ulid::Ulid::generate())),
        scratch_budget: 1 << 30,
    };
    run(&job, &mut Ctx::quiet(dir.join("scratch")))
}

fn ds() -> Value {
    json!({"kind": "dataset", "id": "x"})
}

fn band(path: &Path, b: usize) -> (usize, usize, Vec<f64>) {
    let d = Dataset::open(path).unwrap();
    let (w, h) = d.raster_size();
    let rb = d.rasterband(b).unwrap();
    let nd = rb.no_data_value();
    let v = rb
        .read_as::<f64>((0, 0), (w, h), (w, h), None)
        .unwrap()
        .data()
        .iter()
        .map(|x| if nd.is_some_and(|n| *x == n) { f64::NAN } else { *x })
        .collect();
    (w, h, v)
}

// ------------------------------------------------------------------ TERRAIN-02

#[test]
fn analytic_plane_across_window_boundaries() {
    let d = tmp("plane");
    // z = 100 + 0.2·x_east + 0.1·y_north (metres): 600 rows span three 256-row strips.
    let (w, h) = (20, 600);
    let plane =
        dem(&d, "plane", w, h, "m", |r, c| 100.0 + 0.2 * (c as f64 * 10.0) + 0.1 * ((h - r) as f64 * 10.0));
    let s = go(&d, json!({"tool": "slope", "input": ds()}), &plane).unwrap();
    let (_, _, sv) = band(&s.path, 1);
    let want = (0.2f64.hypot(0.1)).atan().to_degrees();
    for r in 0..h {
        for c in 0..w {
            let v = sv[r * w + c];
            if r == 0 || c == 0 || r == h - 1 || c == w - 1 {
                assert!(v.is_nan(), "edge cell ({r},{c}) must be NoData");
            } else {
                assert!((v - want).abs() < 1e-4, "slope at ({r},{c}) = {v}, want {want}");
            }
        }
    }
    // The rows on both sides of the 256-row strip boundary are identical (no seam).
    assert_eq!(sv[255 * w + 5], sv[256 * w + 5]);
    let p = go(&d, json!({"tool": "slope", "input": ds(), "units": "percent"}), &plane).unwrap();
    assert!((band(&p.path, 1).2[300 * w + 10] - 100.0 * 0.2f64.hypot(0.1)).abs() < 1e-3);
    // Aspect: downslope (−0.2, −0.1) faces WSW = 180° + atan(2).
    let a = go(&d, json!({"tool": "aspect", "input": ds()}), &plane).unwrap();
    assert!((band(&a.path, 1).2[300 * w + 10] - (180.0 + 2f64.atan().to_degrees())).abs() < 1e-3);
    // Hillshade with the sun from the NW at 45°: n·L by hand.
    let hs =
        go(&d, json!({"tool": "hillshade", "input": ds(), "azimuth": 315, "altitude": 45}), &plane).unwrap();
    let (az, alt) = (315f64.to_radians(), 45f64.to_radians());
    let cos_i =
        (-0.2 * az.sin() * alt.cos() - 0.1 * az.cos() * alt.cos() + alt.sin()) / (1.0 + 0.05f64).sqrt();
    assert!((band(&hs.path, 1).2[300 * w + 10] - 255.0 * cos_i).abs() < 1e-3);
    assert_eq!(hs.stats["unit"], "0–255");
}

#[test]
fn flats_nodata_and_units_are_explicit() {
    let d = tmp("flat");
    let flat = dem(&d, "flat", 10, 10, "m", |r, c| if r == 5 && c == 5 { -9999.0 } else { 50.0 });
    let a = go(&d, json!({"tool": "aspect", "input": ds()}), &flat).unwrap();
    let (w, _, v) = band(&a.path, 1);
    assert_eq!(v[2 * w + 2], -1.0, "flat cells have aspect −1");
    for (r, c) in [(4, 4), (4, 5), (6, 6), (5, 5)] {
        assert!(v[r * w + c].is_nan(), "({r},{c}) touches NoData");
    }
    assert!(a.stats["flatCells"].as_u64().unwrap() > 0);
    // No unit in the file: ask. Feet change the slope.
    let nou = dem(&d, "nounit", 10, 10, "", |_, c| c as f64 * 10.0);
    let e = go(&d, json!({"tool": "slope", "input": ds()}), &nou).unwrap_err();
    assert_eq!(e.param.as_deref(), Some("options.verticalUnits"));
    let ft =
        go(&d, json!({"tool": "slope", "input": ds(), "options": {"verticalUnits": "ft"}}), &nou).unwrap();
    assert!((band(&ft.path, 1).2[5 * 10 + 5] - 0.3048f64.atan().to_degrees()).abs() < 1e-4);
}

/// GDAL's gdaldem (an independent implementation of the same formulas) on a real DEM.
#[test]
fn hillshade_and_slope_match_gdaldem_on_a_real_dem() {
    let d = tmp("gdaldem");
    let src = Dataset::open(PathBuf::from(FIX).join("dem_firenze_fiesole.tif")).unwrap();
    // A projected copy (UTM 32N, 30 m, bilinear) so both tools see the same grid.
    let utm = d.join("fiesole-utm.tif");
    let args: Vec<std::ffi::CString> = [
        "-t_srs",
        "EPSG:32632",
        "-tr",
        "30",
        "30",
        "-r",
        "bilinear",
        "-ot",
        "Float32",
        "-dstnodata",
        "-9999",
        "-q",
    ]
    .iter()
    .map(|a| std::ffi::CString::new(*a).unwrap())
    .collect();
    let mut p: Vec<*mut std::ffi::c_char> = args.iter().map(|a| a.as_ptr() as *mut _).collect();
    p.push(std::ptr::null_mut());
    let dst = std::ffi::CString::new(utm.to_string_lossy().as_ref()).unwrap();
    // SAFETY: NULL-terminated argv, valid handles.
    unsafe {
        let o = gdal_sys::GDALWarpAppOptionsNew(p.as_mut_ptr(), std::ptr::null_mut());
        let mut s = [src.c_dataset()];
        let mut u = 0;
        let r = gdal_sys::GDALWarp(dst.as_ptr(), std::ptr::null_mut(), 1, s.as_mut_ptr(), o, &mut u);
        gdal_sys::GDALWarpAppOptionsFree(o);
        gdal_sys::GDALClose(r);
    }
    let input = LayerFile { path: utm.clone(), layer: "raster".into(), label: "fiesole".into() };
    let ours = go(&d, json!({"tool": "hillshade", "input": ds(), "options": {"verticalUnits": "m"}}), &input)
        .unwrap();
    let gd = |mode: &str, extra: &[&str]| -> PathBuf {
        let out = d.join(format!("gdaldem-{mode}.tif"));
        let a: Vec<std::ffi::CString> = extra.iter().map(|x| std::ffi::CString::new(*x).unwrap()).collect();
        let mut pp: Vec<*mut std::ffi::c_char> = a.iter().map(|x| x.as_ptr() as *mut _).collect();
        pp.push(std::ptr::null_mut());
        let m = std::ffi::CString::new(mode).unwrap();
        let o2 = std::ffi::CString::new(out.to_string_lossy().as_ref()).unwrap();
        let s = Dataset::open(&utm).unwrap();
        // SAFETY: as above.
        unsafe {
            let opts = gdal_sys::GDALDEMProcessingOptionsNew(pp.as_mut_ptr(), std::ptr::null_mut());
            let mut u = 0;
            let r = gdal_sys::GDALDEMProcessing(
                o2.as_ptr(),
                s.c_dataset(),
                m.as_ptr(),
                std::ptr::null(),
                opts,
                &mut u,
            );
            gdal_sys::GDALDEMProcessingOptionsFree(opts);
            gdal_sys::GDALClose(r);
        }
        out
    };
    let ref_hs = gd("hillshade", &["-az", "315", "-alt", "45"]);
    let (w, h, a) = band(&ours.path, 1);
    let (_, _, b) = band(&ref_hs, 1);
    // gdaldem writes 1 + 254·cos(i) as a byte (0 = NoData).
    let mut max_diff: f64 = 0.0;
    let mut n = 0;
    for i in 0..w * h {
        if a[i].is_finite() && b[i].is_finite() && b[i] > 0.0 {
            max_diff = max_diff.max((1.0 + 254.0 * a[i] / 255.0 - b[i]).abs());
            n += 1;
        }
    }
    assert!(n > 40_000, "{n} comparable cells");
    assert!(max_diff <= 1.0, "hillshade differs from gdaldem by {max_diff}");
    let ref_slope = gd("slope", &[]);
    let s =
        go(&d, json!({"tool": "slope", "input": ds(), "options": {"verticalUnits": "m"}}), &input).unwrap();
    let (_, _, sa) = band(&s.path, 1);
    let (_, _, sb) = band(&ref_slope, 1);
    let worst = (0..w * h)
        .filter(|i| sa[*i].is_finite() && sb[*i].is_finite())
        .map(|i| (sa[i] - sb[i]).abs())
        .fold(0.0, f64::max);
    assert!(worst < 1e-3, "slope differs from gdaldem by {worst}°");
}

// ------------------------------------------------------------------ TERRAIN-01

#[test]
fn contours_profiles_and_terrain_tiles() {
    let d = tmp("contour");
    // z = 0.5 · x (metres east of the origin): contours at 10 m are north–south lines, 20 m apart.
    let (w, h) = (41, 31);
    let ramp = dem(&d, "ramp", w, h, "m", |_, c| 0.5 * (c as f64 * 10.0 + 5.0));
    let out = go(&d, json!({"tool": "contours", "input": ds(), "interval": 10}), &ramp).unwrap();
    let levels = out.stats["levels"].as_array().unwrap();
    // Cell centres span x = 5..405 m → z = 2.5..202.5: levels 10..200.
    assert_eq!(levels.len(), 20);
    // GDAL's contours run to the outer edge of the grid (pixel-is-area): h · 10 m = 310 m.
    for l in levels {
        assert!((l["lengthM"].as_f64().unwrap() - 310.0).abs() < 1e-6, "{l}");
    }
    assert_eq!(out.stats["elevationRange"], json!([10.0, 200.0]));
    let gd = Dataset::open(&out.path).unwrap();
    let mut lyr = gd.layer(0).unwrap();
    let f = lyr.features().next().unwrap();
    assert_eq!(
        f.field_as_double(1).unwrap(),
        f.field_as_double(0).unwrap(),
        "elev_m equals elev for a DEM in metres"
    );

    // Profiles: explicit interval and interpolation; exact on a plane; gaps outside.
    let src = ElevationSource {
        id: "user:ramp".into(),
        title: "ramp".into(),
        crs: "EPSG:32632".into(),
        spacing_m: [10.0, 10.0],
        spacing_label: "10 m".into(),
        vertical_units: Some(solvor_workspace_data::analysis::VerticalUnits::M),
        vertical_datum: None,
        bounds: [0.0; 4],
        width: w,
        height: h,
        documentation: String::new(),
        path: ramp.path.clone(),
    };
    let t = solvor_workspace_data::crs::Transformer::new("EPSG:32632", "EPSG:4326", None).unwrap();
    let a = t.point(600_100.0, 4_849_850.0).unwrap();
    let b = t.point(600_300.0, 4_849_850.0).unwrap();
    let c = t.point(600_600.0, 4_849_850.0).unwrap(); // beyond the east edge (410 m)
    let p = terrain::profile(
        &src,
        &ProfileRequest {
            line: vec![[a.0, a.1], [b.0, b.1], [c.0, c.1]],
            interval_m: 25.0,
            interpolation: Interpolation::Bilinear,
            source: src.id.clone(),
        },
    )
    .unwrap();
    let s = p["samples"].as_array().unwrap();
    assert!((s[0]["elevationM"].as_f64().unwrap() - 50.0).abs() < 0.05, "{}", s[0]);
    assert!(
        (s[4]["elevationM"].as_f64().unwrap() - (50.0 + 0.5 * s[4]["distanceM"].as_f64().unwrap())).abs()
            < 0.1,
        "{}",
        s[4]
    );
    assert!(p["gaps"].as_u64().unwrap() > 0, "samples past the edge are gaps");
    assert!(s.last().unwrap()["elevationM"].is_null());
    assert!(p["gainM"].as_f64().unwrap() > 140.0 && p["lossM"].as_f64().unwrap() == 0.0);

    // Terrain-RGB tiles decode to the DEM heights.
    let lonlat = t.point(600_200.0, 4_849_850.0).unwrap();
    let z = 15u8;
    let n = (1u32 << z) as f64;
    let x = ((lonlat.0 + 180.0) / 360.0 * n) as u32;
    let la = lonlat.1.to_radians();
    let y = ((1.0 - (la.tan() + 1.0 / la.cos()).ln() / std::f64::consts::PI) / 2.0 * n) as u32;
    let png =
        terrain::terrain_tile(&ramp.path, Some(solvor_workspace_data::analysis::VerticalUnits::M), z, x, y)
            .unwrap()
            .unwrap();
    let mem = format!("/vsimem/t-{}.png", ulid::Ulid::generate());
    gdal::vsi::create_mem_file(&mem, png).unwrap();
    let td = Dataset::open(&mem).unwrap();
    let px = |b: usize| {
        td.rasterband(b)
            .unwrap()
            .read_as::<f64>((0, 0), (256, 256), (256, 256), None)
            .unwrap()
            .data()
            .to_vec()
    };
    let (r, g, bb) = (px(1), px(2), px(3));
    let heights: Vec<f64> = (0..65536)
        .map(|i| -10000.0 + (r[i] * 65536.0 + g[i] * 256.0 + bb[i]) * 0.1)
        .filter(|h| *h > 1.0)
        .collect();
    assert!(!heights.is_empty());
    assert!(heights.iter().all(|h| (0.0..=210.0).contains(h)), "decoded heights within the DEM range");
    let _ = td.metadata();
}

// ------------------------------------------------------------------ TERRAIN-03

fn valley() -> LayerFile {
    LayerFile {
        path: PathBuf::from(FIX).join("synthetic_valley_dem.tif"),
        layer: "raster".into(),
        label: "valley".into(),
    }
}

#[test]
fn synthetic_valley_matches_the_grass_oracle() {
    let d = tmp("valley");
    let opts = json!({"verticalUnits": "m"});
    let dir = go(&d, json!({"tool": "flowDirection", "input": ds(), "options": opts}), &valley()).unwrap();
    let (w, _, dv) = band(&dir.path, 1);
    // AOI cell (ri, ci) is grid (ri + 1, ci + 1); the floor is ci = 10.
    let at = |v: &Vec<f64>, ri: usize, ci: usize| v[(ri + 1) * w + ci + 1];
    for ri in 0..21 {
        assert_eq!(at(&dv, ri, 10), 4.0, "floor flows S at row {ri}");
        assert_eq!(at(&dv, ri, 3), 1.0, "west of the floor flows E");
        assert_eq!(at(&dv, ri, 15), 16.0, "east of the floor flows W");
    }
    assert_eq!(dv[0], 0.0, "edge cells drain off the region");
    let acc = go(&d, json!({"tool": "flowAccumulation", "input": ds(), "options": opts}), &valley()).unwrap();
    let (_, _, av) = band(&acc.path, 1);
    let floor: Vec<f64> = (0..21).map(|ri| at(&av, ri, 10)).collect();
    let want: Vec<f64> = (0..21).map(|ri| 21.0 * (ri as f64 + 1.0)).collect();
    assert_eq!(floor, want, "GRASS r.watershed: 21·(r+1), outlet 441");
    assert_eq!(acc.stats["conservation"]["balanced"], true);
    // The ring would drain inward: the whole AOI is flagged as possibly clipped (GRASS: 441).
    let (_, _, cv) = band(&acc.path, 2);
    let flagged =
        (0..21).flat_map(|r| (0..21).map(move |c| (r, c))).filter(|(r, c)| at(&cv, *r, *c) == 1.0).count();
    assert_eq!(flagged, 441);

    // Watershed at the outlet (AOI row 20 on the floor), snapped within 5 m.
    let t = solvor_workspace_data::crs::Transformer::new("EPSG:32632", "EPSG:4326", None).unwrap();
    let (lon, lat) = t.point(600_105.0, 4_850_005.0).unwrap();
    let ws = go(
        &d,
        json!({"tool": "watershed", "input": ds(), "outlet": [lon, lat], "snapM": 5, "options": opts}),
        &valley(),
    )
    .unwrap();
    assert_eq!(ws.stats["basinCells"], 441);
    assert_eq!(ws.stats["basinAreaM2"], 44_100.0);
    assert!((ws.stats["polygonAreaM2"].as_f64().unwrap() - 44_100.0).abs() < 1e-6);
    assert_eq!(ws.stats["clippedUpstream"], true);
    assert!(!ws.warnings.is_empty());

    // Streams with a 30-cell threshold: one link on the floor, 200 m long (GRASS: 200 m).
    let st =
        go(&d, json!({"tool": "streams", "input": ds(), "thresholdCells": 30, "options": opts}), &valley())
            .unwrap();
    assert_eq!(st.stats["links"], 1);
    assert!((st.stats["totalLengthM"].as_f64().unwrap() - 200.0).abs() < 1e-9);
    let sd = Dataset::open(&st.path).unwrap();
    let mut l = sd.layer(0).unwrap();
    let f = l.features().next().unwrap();
    let g = f.geometry().unwrap();
    for i in 0..g.point_count() {
        assert!((g.get_point(i as i32).0 - 600_105.0).abs() < 1e-9, "the stream lies on x = 600105");
    }

    // Disk-backed mode (memory budget 0) gives the same result.
    let disk =
        go(&d, json!({"tool": "flowAccumulation", "input": ds(), "memoryMb": 0, "options": opts}), &valley())
            .unwrap();
    assert_eq!(disk.stats["diskBacked"], true);
    assert_eq!(disk.digest, acc.digest);
}

#[test]
fn direction_byte_output_keeps_the_existing_digest_and_statistics() {
    let d = tmp("direction-bytes");
    let input = dem(&d, "slope", 5, 5, "m", |r, c| if (r, c) == (0, 0) { -9999.0 } else { 100.0 - r as f64 });
    let output =
        go(&d, json!({"tool": "flowDirection", "input": ds(), "options": {"verticalUnits": "m"}}), &input)
            .unwrap();
    let (_, h, pixels) = band(&output.path, 1);
    assert!(pixels[0].is_nan());
    let grid = Grid::of(&Dataset::open(&output.path).unwrap(), "directions").unwrap();
    let mut original = RasterWriter::create(
        &d.join("reference"),
        &grid,
        &["D8 direction".into()],
        OutType::Keep(GdalDataType::UInt8, 255.0),
    )
    .unwrap();
    original.write(1, 0, h, &pixels).unwrap();
    let reference = original.finish(Map::new(), vec![]).unwrap();
    assert_eq!(output.digest, reference.digest);
    assert_eq!(output.stats["bands"], reference.stats["bands"]);
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn depressions_are_filled_to_their_spill_level() {
    let d = tmp("pit");
    // A bowl with a 3 × 3 pit 5 m deep, draining west.
    let bowl = dem(&d, "bowl", 15, 15, "m", |r, c| {
        let base = 100.0 + c as f64 * 1.0;
        if (6..=8).contains(&r) && (6..=8).contains(&c) { base - 5.0 } else { base }
    });
    let f = go(&d, json!({"tool": "fillSinks", "input": ds()}), &bowl).unwrap();
    assert_eq!(f.stats["filledCells"], 9);
    let (w, _, v) = band(&f.path, 1);
    // Filled to the lowest rim (column 5 → 105 m), plus the tiny ε gradient.
    for r in 6..=8 {
        for c in 6..=8 {
            assert!((v[r * w + c] - 105.0).abs() < 1e-3, "{}", v[r * w + c]);
        }
    }
    let acc = go(&d, json!({"tool": "flowAccumulation", "input": ds()}), &bowl).unwrap();
    assert_eq!(acc.stats["conservation"]["balanced"], true);
}
