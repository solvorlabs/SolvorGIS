//! Raster and EO engine against independent answers (ANALYSIS-04, EO-02..07).
//!
//! Every expected value is computed here by hand, by a closed formula, or straight from the
//! fixture's stored pixel values with the published sensor rules (pixel oracles), never by the
//! engine itself.

use std::path::{Path, PathBuf};

use gdal::{
    Dataset, DriverManager, Metadata,
    raster::Buffer,
    spatial_ref::{AxisMappingStrategy, SpatialRef},
    vector::{Feature, Geometry, LayerAccess, LayerOptions, OGRwkbGeometryType},
};
use serde_json::{Value, json};
use solvor_workspace_data::analysis::{AnalysisSpec, Ctx, JobError, LayerFile, RunOutput, WorkerJob, run};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/small/raster");

fn fixture(name: &str) -> LayerFile {
    LayerFile { path: PathBuf::from(ROOT).join(name), layer: "raster".into(), label: name.into() }
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solvor-raster-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Band<'a> {
    name: &'a str,
    nodata: Option<f64>,
    scale: Option<(f64, f64)>,
    data: Vec<f64>,
}

fn band<'a>(name: &'a str, nodata: Option<f64>, data: &[f64]) -> Band<'a> {
    Band { name, nodata, scale: None, data: data.to_vec() }
}

/// Write a GeoTIFF (`u16`: UInt16, else Float32).
#[allow(clippy::too_many_arguments)] // a test helper spelling out every property of the file
fn tif(
    dir: &Path,
    name: &str,
    crs: &str,
    gt: [f64; 6],
    w: usize,
    h: usize,
    u16: bool,
    bands: &[Band],
) -> LayerFile {
    let path = dir.join(format!("{name}.tif"));
    let drv = DriverManager::get_driver_by_name("GTiff").unwrap();
    let mut ds = if u16 {
        drv.create_with_band_type::<u16, _>(&path, w, h, bands.len()).unwrap()
    } else {
        drv.create_with_band_type::<f32, _>(&path, w, h, bands.len()).unwrap()
    };
    ds.set_geo_transform(&gt).unwrap();
    ds.set_spatial_ref(&SpatialRef::from_definition(crs).unwrap()).unwrap();
    for (i, b) in bands.iter().enumerate() {
        let mut rb = ds.rasterband(i + 1).unwrap();
        // GeoTIFF keeps one NoData value per file: only set it when given.
        if b.nodata.is_some() {
            rb.set_no_data_value(b.nodata).unwrap();
        }
        rb.set_description(b.name).unwrap();
        if let Some((s, o)) = b.scale {
            rb.set_scale(s).unwrap();
            rb.set_offset(o).unwrap();
        }
        let mut buf = Buffer::new((w, h), b.data.clone());
        rb.write((0, 0), (w, h), &mut buf).unwrap();
    }
    drop(ds);
    LayerFile { path, layer: "raster".into(), label: name.into() }
}

fn polygons(dir: &Path, name: &str, epsg: u32, wkts: &[&str]) -> LayerFile {
    let path = dir.join(format!("{name}.gpkg"));
    let drv = DriverManager::get_driver_by_name("GPKG").unwrap();
    let mut ds = drv.create_vector_only(&path).unwrap();
    let mut srs = SpatialRef::from_epsg(epsg).unwrap();
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let lyr = ds
        .create_layer(LayerOptions {
            name,
            srs: Some(&srs),
            ty: OGRwkbGeometryType::wkbPolygon,
            options: None,
        })
        .unwrap();
    lyr.create_defn_fields(&[("zone", gdal::vector::OGRFieldType::OFTInteger)]).unwrap();
    for (i, wkt) in wkts.iter().enumerate() {
        let mut f = Feature::new(lyr.defn()).unwrap();
        f.set_geometry(Geometry::from_wkt(wkt).unwrap()).unwrap();
        f.set_field_integer(0, i as i32 + 1).unwrap();
        f.create(&lyr).unwrap();
    }
    LayerFile { path, layer: name.into(), label: name.into() }
}

#[allow(clippy::result_large_err)]
fn go(dir: &Path, v: Value, inputs: &[(&str, &LayerFile)]) -> Result<RunOutput, JobError> {
    let spec: AnalysisSpec = serde_json::from_value(v).unwrap();
    let job = WorkerJob {
        resources: Default::default(),
        spec,
        inputs: inputs.iter().map(|(k, v)| (k.to_string(), (*v).clone())).collect(),
        output_dir: dir.join(format!("out-{}", ulid::Ulid::generate())),
        scratch_budget: 1 << 30,
    };
    run(&job, &mut Ctx::quiet(dir.join("scratch")))
}

fn ds() -> Value {
    json!({"kind": "dataset", "id": "x"})
}

/// (geotransform, width, height, bands with NaN for NoData).
fn read(path: &Path) -> ([f64; 6], usize, usize, Vec<Vec<f64>>) {
    let d = Dataset::open(path).unwrap();
    let (w, h) = d.raster_size();
    let mut bands = Vec::new();
    for i in 1..=d.raster_count() {
        let b = d.rasterband(i).unwrap();
        let nd = b.no_data_value();
        let v = b.read_as::<f64>((0, 0), (w, h), (w, h), None).unwrap().data().to_vec();
        bands.push(v.into_iter().map(|x| if nd.is_some_and(|n| x == n) { f64::NAN } else { x }).collect());
    }
    (d.geo_transform().unwrap(), w, h, bands)
}

fn same(a: f64, b: f64, tol: f64) -> bool {
    (a.is_nan() && b.is_nan()) || (a - b).abs() <= tol
}

fn vector_rows(out: &RunOutput) -> Vec<serde_json::Map<String, Value>> {
    let d = Dataset::open(&out.path).unwrap();
    let mut l = d.layer_by_name(&out.layer).unwrap();
    let names: Vec<String> = out.fields.iter().map(|f| f.name.clone()).collect();
    l.features()
        .map(|f| {
            names
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let v = match f.field(i).unwrap() {
                        Some(gdal::vector::FieldValue::RealValue(x)) => json!(x),
                        Some(gdal::vector::FieldValue::IntegerValue(x)) => json!(x),
                        Some(gdal::vector::FieldValue::Integer64Value(x)) => json!(x),
                        Some(gdal::vector::FieldValue::StringValue(s)) => json!(s),
                        _ => Value::Null,
                    };
                    (n.clone(), v)
                })
                .collect()
        })
        .collect()
}

const RD: &str = "EPSG:28992";

// ------------------------------------------------------------------ ANALYSIS-04

#[test]
fn calculator_nodata_and_division_by_zero() {
    let d = tmp("calc");
    let gt = [0.0, 10.0, 0.0, 30.0, 0.0, -10.0];
    let a = tif(&d, "a", RD, gt, 3, 1, false, &[band("v", Some(-1.0), &[4.0, -1.0, 6.0])]);
    let b = tif(&d, "b", RD, gt, 3, 1, false, &[band("v", Some(-1.0), &[2.0, 5.0, 0.0])]);
    let out = go(
        &d,
        json!({"tool": "rasterCalc", "inputs": [ds(), ds()], "expression": "a / b"}),
        &[("a", &a), ("b", &b)],
    )
    .unwrap();
    let (_, _, _, v) = read(&out.path);
    assert_eq!(v[0][0], 2.0);
    assert!(v[0][1].is_nan(), "NoData input gives NoData");
    assert!(v[0][2].is_nan(), "division by zero gives NoData, not infinity");
    assert_eq!(out.stats["divideByZero"], 1);
    // Conditional and band selection.
    let out = go(&d, json!({"tool": "rasterCalc", "inputs": [ds(), ds()], "expression": "where(isnodata(a.1), 0, a + b.v * 2)"}), &[("a", &a), ("b", &b)]).unwrap();
    assert_eq!(read(&out.path).3[0], vec![8.0, 0.0, 6.0]);
    let e = go(&d, json!({"tool": "rasterCalc", "inputs": [ds()], "expression": "a.B99"}), &[("a", &a)])
        .unwrap_err();
    assert!(e.message.contains("band 99"), "{}", e.message);
}

#[test]
fn weighted_sum_and_class_thresholds() {
    let d = tmp("wsum");
    let gt = [0.0, 10.0, 0.0, 10.0, 0.0, -10.0];
    let a = tif(&d, "a", RD, gt, 3, 1, false, &[band("a", Some(-9.0), &[1.0, 2.0, 3.0])]);
    let b = tif(&d, "b", RD, gt, 3, 1, false, &[band("b", Some(-9.0), &[10.0, 20.0, -9.0])]);
    let out = go(
        &d,
        json!({"tool": "weightedOverlay", "inputs": [ds(), ds()], "weights": [0.25, 0.75]}),
        &[("a", &a), ("b", &b)],
    )
    .unwrap();
    let v = &read(&out.path).3[0];
    assert_eq!(&v[..2], &[0.25 * 1.0 + 0.75 * 10.0, 0.25 * 2.0 + 0.75 * 20.0]);
    assert!(v[2].is_nan());
    let out = go(
        &d,
        json!({"tool": "weightedOverlay", "inputs": [ds(), ds()], "weights": [1, 3], "normalize": true}),
        &[("a", &a), ("b", &b)],
    )
    .unwrap();
    assert_eq!(read(&out.path).3[0][..2], [7.75, 15.5]);

    let c = tif(
        &d,
        "c",
        RD,
        [0.0, 10.0, 0.0, 10.0, 0.0, -10.0],
        6,
        1,
        false,
        &[band("ndvi", Some(-9.0), &[-0.5, 0.0, 0.2, 0.5, 0.9, -9.0])],
    );
    let classes =
        json!([{"max": 0.2, "value": 1}, {"min": 0.2, "max": 0.5, "value": 2}, {"min": 0.5, "value": 3}]);
    let out =
        go(&d, json!({"tool": "reclassify", "input": ds(), "classes": classes}), &[("input", &c)]).unwrap();
    let v = &read(&out.path).3[0];
    assert_eq!(&v[..5], &[1.0, 1.0, 2.0, 3.0, 3.0], "lower bounds are inclusive, upper bounds exclusive");
    assert!(v[5].is_nan());
    assert_eq!(out.stats["classCounts"], json!([2, 1, 2]));
    let overlap = json!([{"max": 0.3, "value": 1}, {"min": 0.2, "value": 2}]);
    let e = go(&d, json!({"tool": "reclassify", "input": ds(), "classes": overlap}), &[("input", &c)])
        .unwrap_err();
    assert!(e.message.contains("overlap"));
}

#[test]
fn zonal_rules_against_hand_sums() {
    let d = tmp("zonal");
    // 4 × 4 cells of 10 m from (0, 40); value = 1 + 4·row + col.
    let vals: Vec<f64> = (0..16).map(|i| 1.0 + i as f64).collect();
    let r = tif(&d, "grid", RD, [0.0, 10.0, 0.0, 40.0, 0.0, -10.0], 4, 4, false, &[band("v", None, &vals)]);
    let z = polygons(&d, "zone", 28992, &["POLYGON((6 16,24 16,24 34,6 34,6 16))"]);
    let run_rule = |rule: &str| {
        let out = go(
            &d,
            json!({"tool": "zonal", "zones": ds(), "raster": ds(), "rule": rule}),
            &[("zones", &z), ("raster", &r)],
        )
        .unwrap();
        vector_rows(&out).remove(0)
    };
    // Columns 0..2 cover x 0–30, rows 0..2 cover y 40–10. Overlap of x 6–24 and y 16–34:
    let fx = [0.4, 1.0, 0.4];
    let fy = [0.0, 0.4, 1.0, 0.4]; // row 0 (y 30–40) overlaps 30–34 → 0.4, row 1 full, row 2 (10–20) → 0.4
    let fy = [fy[1], fy[2], fy[3]];
    let (mut sum, mut cnt) = (0.0, 0.0);
    for (ri, wy) in fy.iter().enumerate() {
        for (ci, wx) in fx.iter().enumerate() {
            sum += vals[ri * 4 + ci] * wx * wy;
            cnt += wx * wy;
        }
    }
    let f = run_rule("fractional");
    assert!((f["zs_sum"].as_f64().unwrap() - sum).abs() < 1e-9, "{} vs {sum}", f["zs_sum"]);
    assert!((f["zs_count"].as_f64().unwrap() - cnt).abs() < 1e-9);
    let c = run_rule("centre");
    assert_eq!(c["zs_count"], json!(1.0), "only the centre (15, 25) is inside");
    assert_eq!(c["zs_sum"], json!(vals[5]));
    let t = run_rule("allTouched");
    assert_eq!(t["zs_count"], json!(9.0));
    assert_eq!(t["zs_max"], json!(vals[10]));
}

#[test]
fn worldpop_fractional_boundary_total() {
    let d = tmp("worldpop");
    let wp = fixture("worldpop_delft_2025.tif");
    let (gt, w, h, v) = read(&wp.path);
    // A box whose edges cut through pixels, and its two halves.
    let (x0, x1, y0, y1, xm) = (4.3512, 4.3743, 51.9987, 52.0151, 4.3601);
    let rect = |a: f64, b: f64| format!("POLYGON(({a} {y0},{b} {y0},{b} {y1},{a} {y1},{a} {y0}))");
    // Hand oracle: for an axis-aligned box the covered fraction of a pixel is the product of
    // the covered fractions of its column and row intervals.
    let oracle = |a: f64, b: f64| {
        let mut s = 0.0;
        for r in 0..h {
            let (top, bot) = (gt[3] + r as f64 * gt[5], gt[3] + (r + 1) as f64 * gt[5]);
            let fy = ((top.min(y1) - bot.max(y0)) / (top - bot)).max(0.0);
            for c in 0..w {
                let (l, rr) = (gt[0] + c as f64 * gt[1], gt[0] + (c + 1) as f64 * gt[1]);
                let fx = ((rr.min(b) - l.max(a)) / (rr - l)).max(0.0);
                let x = v[0][r * w + c];
                if x.is_finite() {
                    s += x * fx * fy;
                }
            }
        }
        s
    };
    let (r0, r1, r2) = (rect(x0, x1), rect(x0, xm), rect(xm, x1));
    let z = polygons(&d, "zones", 4326, &[r0.as_str(), r1.as_str(), r2.as_str()]);
    let out = go(
        &d,
        json!({"tool": "zonal", "zones": ds(), "raster": ds(), "rule": "fractional"}),
        &[("zones", &z), ("raster", &wp)],
    )
    .unwrap();
    let rows = vector_rows(&out);
    let sums: Vec<f64> = rows.iter().map(|r| r["zs_sum"].as_f64().unwrap()).collect();
    let want = oracle(x0, x1);
    assert!(want > 1000.0, "the box holds people: {want}");
    assert!((sums[0] - want).abs() / want < 1e-9, "{} vs {want}", sums[0]);
    assert!((sums[1] + sums[2] - sums[0]).abs() / want < 1e-9, "halves add up to the whole");
    assert!((sums[1] - oracle(x0, xm)).abs() / want < 1e-9);
}

// ------------------------------------------------------------------ EO-02..05

/// Stored values of the Sentinel-2 fixture and the NDVI oracle (scale 1e-4, offset −0.1,
/// NoData 0, SCL classes 0, 1, 3, 8, 9, 10 masked).
fn s2_oracle(name: &str) -> (Vec<f64>, u64) {
    let (_, _, _, v) = read(&PathBuf::from(ROOT).join(name));
    let (red, nir, scl) = (&v[2], &v[3], &v[4]);
    let mut masked = 0;
    let out = (0..red.len())
        .map(|i| {
            if !(red[i].is_finite() && nir[i].is_finite()) {
                return f64::NAN;
            }
            if !scl[i].is_finite() || [0.0, 1.0, 3.0, 8.0, 9.0, 10.0].contains(&scl[i]) {
                masked += 1;
                return f64::NAN;
            }
            let (r, n) = (red[i] * 1e-4 - 0.1, nir[i] * 1e-4 - 0.1);
            if n + r == 0.0 { f64::NAN } else { (n - r) / (n + r) }
        })
        .collect();
    (out, masked)
}

#[test]
fn ndvi_with_cloud_mask_matches_the_pixel_oracle() {
    let d = tmp("ndvi");
    for scene in ["s2_firenze_2025-06-13.tif", "s2_firenze_2025-08-22.tif", "s2_firenze_2025-09-19.tif"] {
        let f = fixture(scene);
        let out = go(&d, json!({"tool": "index", "input": ds(), "index": "ndvi"}), &[("input", &f)]).unwrap();
        let (want, masked) = s2_oracle(scene);
        let (gt, w, h, got) = read(&out.path);
        assert_eq!((w, h), (288, 231));
        assert_eq!(gt, [679850.0, 10.0, 0.0, 4849950.0, 0.0, -10.0], "the result keeps the scene grid");
        let bad = (0..want.len()).filter(|i| !same(want[*i], got[0][*i], 1e-6)).count();
        assert_eq!(bad, 0, "{scene}: pixels differing from the oracle");
        assert_eq!(out.stats["maskedPixels"], json!(masked), "{scene}");
        if scene.contains("08-22") {
            // The partly cloudy date: SCL 3, 8 and 9 cover 6 284 pixels (fixture manifest).
            assert_eq!(masked, 6284);
        }
        assert!(out.stats["label"].as_str().unwrap().contains("imagery-based indicator"));
        assert_eq!(out.stats["sensor"], "Sentinel-2 MSI");
        // Unit and product recorded in the file.
        let ds_ = Dataset::open(&out.path).unwrap();
        assert_eq!(ds_.metadata_item("SOLVOR_PRODUCT", "").as_deref(), Some("NDVI"));
    }
    // NDWI = (green − nir) / (green + nir), checked on one clear pixel.
    let f = fixture("s2_firenze_2025-06-13.tif");
    let out = go(
        &d,
        json!({"tool": "index", "input": ds(), "index": "ndwi", "cloudMask": false}),
        &[("input", &f)],
    )
    .unwrap();
    let (_, _, _, src) = read(&f.path);
    let (_, w, _, got) = read(&out.path);
    let i = 100 * w + 100;
    let (g, n) = (src[1][i] * 1e-4 - 0.1, src[3][i] * 1e-4 - 0.1);
    assert!((got[0][i] - (g - n) / (g + n)).abs() < 1e-6);
    assert!(out.stats["cloudMask"].is_null());
}

#[test]
fn missing_scaling_and_misaligned_grids_ask() {
    let d = tmp("ask");
    let gt = [0.0, 10.0, 0.0, 20.0, 0.0, -10.0];
    let raw = tif(
        &d,
        "raw",
        "EPSG:32632",
        gt,
        2,
        2,
        true,
        &[
            band("B04", Some(0.0), &[1000.0, 1200.0, 0.0, 900.0]),
            band("B08", Some(0.0), &[3000.0, 3100.0, 0.0, 2800.0]),
        ],
    );
    let e = go(
        &d,
        json!({"tool": "index", "input": ds(), "index": "ndvi", "cloudMask": false}),
        &[("input", &raw)],
    )
    .unwrap_err();
    assert_eq!((e.code.as_str(), e.param.as_deref()), ("choice_required", Some("options.scaling")));
    let out = go(&d, json!({"tool": "index", "input": ds(), "index": "ndvi", "cloudMask": false, "options": {"scaling": "s2L2a"}}), &[("input", &raw)]).unwrap();
    let (r, n) = (1000.0 * 1e-4 - 0.1, 3000.0 * 1e-4 - 0.1);
    assert!((read(&out.path).3[0][0] - (n - r) / (n + r)).abs() < 1e-6);
    let e = go(
        &d,
        json!({"tool": "index", "input": ds(), "index": "ndvi", "options": {"scaling": "s2L2a"}}),
        &[("input", &raw)],
    )
    .unwrap_err();
    assert!(e.message.contains("no quality band"), "{}", e.message);

    let a = tif(&d, "a", RD, gt, 2, 2, false, &[band("v", None, &[1.0, 2.0, 3.0, 4.0])]);
    let shifted = tif(
        &d,
        "b",
        RD,
        [5.0, 10.0, 0.0, 20.0, 0.0, -10.0],
        2,
        2,
        false,
        &[band("v", None, &[1.0, 2.0, 3.0, 4.0])],
    );
    let e = go(
        &d,
        json!({"tool": "rasterCalc", "inputs": [ds(), ds()], "expression": "a - b"}),
        &[("a", &a), ("b", &shifted)],
    )
    .unwrap_err();
    assert_eq!(e.param.as_deref(), Some("options.resampling"));
    assert_eq!(e.choices.len(), 5);
    let out = go(&d, json!({"tool": "rasterCalc", "inputs": [ds(), ds()], "expression": "a - b", "options": {"resampling": "nearest"}}), &[("a", &a), ("b", &shifted)]).unwrap();
    assert_eq!(read(&out.path).3[0].len(), 4);
}

#[test]
fn clip_mask_mosaic_and_resample_keep_values_nodata_and_seams() {
    let d = tmp("eo3");
    let f = fixture("s2_firenze_2025-06-13.tif");
    let (sgt, sw, sh, src) = read(&f.path);
    // Mosaic of the left and right halves equals the original, grid and values.
    let half = sw / 2;
    let split = |name: &str, x0: usize, w: usize| {
        let p = d.join(format!("{name}.tif"));
        let s = Dataset::open(&f.path).unwrap();
        let args = ["-srcwin", &x0.to_string(), "0", &w.to_string(), &sh.to_string()];
        solvor_workspace_data::import::translate(&s, &p, &args).unwrap();
        LayerFile { path: p, layer: "raster".into(), label: name.into() }
    };
    let (l, r) = (split("left", 0, half), split("right", half, sw - half));
    let out = go(&d, json!({"tool": "mosaic", "inputs": [ds(), ds()]}), &[("a", &l), ("b", &r)]).unwrap();
    let (mgt, mw, mh, m) = read(&out.path);
    assert_eq!((mgt, mw, mh), (sgt, sw, sh), "the seam leaves the geotransform unchanged");
    for b in 0..5 {
        assert!(
            m[b].iter().zip(&src[b]).all(|(x, y)| same(*x, *y, 0.0)),
            "band {b} differs after the mosaic"
        );
    }
    assert_eq!(out.stats["overlapPixels"], 0);
    // Clip to a polygon: inside values unchanged, NoData stays NoData, pixel grid kept.
    let ndvi = go(&d, json!({"tool": "index", "input": ds(), "index": "ndvi"}), &[("input", &f)]).unwrap();
    let ndvi_file = LayerFile { path: ndvi.path.clone(), layer: "raster".into(), label: "ndvi".into() };
    let (ngt, nw, _, nv) = read(&ndvi.path);
    let aoi = polygons(
        &d,
        "aoi",
        32632,
        &["POLYGON((680307 4848800,681500 4848800,681500 4849700,680307 4849700,680307 4848800))"],
    );
    let out = go(
        &d,
        json!({"tool": "clipRaster", "input": ds(), "clip": ds()}),
        &[("input", &ndvi_file), ("clip", &aoi)],
    )
    .unwrap();
    let (cgt, cw, ch, cv) = read(&out.path);
    let (dx, dy) = ((cgt[0] - ngt[0]) / 10.0, (ngt[3] - cgt[3]) / 10.0);
    assert!(dx.fract() == 0.0 && dy.fract() == 0.0, "clipped grid stays on the source pixels");
    let (dx, dy) = (dx as usize, dy as usize);
    for r in 0..ch {
        for c in 0..cw {
            let x = cgt[0] + (c as f64 + 0.5) * 10.0;
            let y = cgt[3] - (r as f64 + 0.5) * 10.0;
            let inside = (680307.0..=681500.0).contains(&x) && (4848800.0..=4849700.0).contains(&y);
            let s = nv[0][(r + dy) * nw + c + dx];
            let g = cv[0][r * cw + c];
            if inside {
                assert!(same(g, s, 0.0), "inside pixel changed at {r},{c}: {g} vs {s}");
            } else {
                assert!(g.is_nan());
            }
        }
    }
    // Resample to 20 m by averaging: one block against the mean of its four valid pixels.
    let out = go(
        &d,
        json!({"tool": "resample", "input": ds(), "cellSize": 20, "method": "average"}),
        &[("input", &ndvi_file)],
    )
    .unwrap();
    let (rgt, rw, _, rv) = read(&out.path);
    assert_eq!((rgt[1], rgt[5]), (20.0, -20.0));
    let (ox, oy) = (((ngt[0] - rgt[0]) / 10.0) as isize, ((rgt[3] - ngt[3]) / 10.0) as isize);
    let (bc, br) = (40usize, 40usize);
    let mut vals = vec![];
    for yy in 0..2 {
        for xx in 0..2 {
            let (sc, sr) = (bc as isize * 2 + xx - ox, br as isize * 2 + yy - oy);
            let v = nv[0][sr as usize * nw + sc as usize];
            if v.is_finite() {
                vals.push(v);
            }
        }
    }
    if !vals.is_empty() {
        let want = vals.iter().sum::<f64>() / vals.len() as f64;
        assert!((rv[0][br * rw + bc] - want).abs() < 1e-5, "{} vs {want}", rv[0][br * rw + bc]);
    }
    let e = go(&d, json!({"tool": "resample", "input": ds(), "cellSize": 20}), &[("input", &ndvi_file)])
        .unwrap_err();
    assert_eq!(e.param.as_deref(), Some("options.resampling"));
}

// ------------------------------------------------------------------ EO-06 surface temperature

#[test]
fn landsat_surface_temperature_scale_offset_and_qa() {
    let d = tmp("lst");
    let gt = [500000.0, 30.0, 0.0, 5800000.0, 0.0, -30.0];
    // fill, clear land, cloud (bit 3), clear but implausible.
    let st = [0.0, 45000.0, 46000.0, 100.0];
    let qa = [1.0, 21824.0, 22280.0, 21824.0];
    let f = tif(
        &d,
        "LC09_L2SP_198024_20250704",
        "EPSG:32631",
        gt,
        4,
        1,
        true,
        &[band("ST_B10", Some(0.0), &st), band("QA_PIXEL", None, &qa)],
    );
    let e = go(&d, json!({"tool": "surfaceTemperature", "input": ds()}), &[("input", &f)]).unwrap_err();
    assert_eq!(e.param.as_deref(), Some("options.scaling"), "no scale in the file: ask, do not guess");
    let k = 45000.0 * 0.00341802 + 149.0;
    let out = go(
        &d,
        json!({"tool": "surfaceTemperature", "input": ds(), "options": {"scaling": "landsatC2"}}),
        &[("input", &f)],
    )
    .unwrap();
    let v = &read(&out.path).3[0];
    assert!(v[0].is_nan(), "fill");
    assert!((v[1] - k).abs() < 1e-3, "{} K vs {k}", v[1]);
    assert!(v[2].is_nan(), "cloud masked");
    assert!(v[3].is_nan(), "100 → 149.3 K is below the plausible range");
    assert_eq!(out.stats["maskedPixels"], 1, "{:?} {:?}", v, out.stats);
    let out = go(&d, json!({"tool": "surfaceTemperature", "input": ds(), "units": "celsius", "options": {"scaling": "landsatC2"}}), &[("input", &f)]).unwrap();
    assert!((read(&out.path).3[0][1] - (k - 273.15)).abs() < 1e-3);
    let ds_ = Dataset::open(&out.path).unwrap();
    assert_eq!(ds_.rasterband(1).unwrap().unit(), "°C");
    // With the file's own scale/offset the choice is not needed.
    let mut b = band("ST_B10", Some(0.0), &st);
    b.scale = Some((0.00341802, 149.0));
    let g = tif(&d, "scaled", "EPSG:32631", gt, 4, 1, true, &[b, band("QA_PIXEL", None, &qa)]);
    let out =
        go(&d, json!({"tool": "surfaceTemperature", "input": ds(), "units": "fahrenheit"}), &[("input", &g)])
            .unwrap();
    assert!((read(&out.path).3[0][1] - ((k - 273.15) * 1.8 + 32.0)).abs() < 1e-3);
}

#[test]
fn landsat_scene_against_the_manifest_oracle() {
    let d = tmp("lst-real");
    let f = fixture("LC09_L2SP_192030_20250913_02_T1_firenze.tif");
    let (_, _, _, src) = read(&f.path);
    // Oracle straight from stored values: ST × 0.00341802 + 149 K where ST ≠ 0 and QA_PIXEL
    // bits 0–4 are clear; the fixture manifest records 12 022 such pixels, mean 304.003 K.
    let (mut n, mut sum) = (0u64, 0.0);
    for (st, qa) in src[2].iter().zip(&src[3]) {
        let q = if qa.is_finite() { *qa as i64 } else { 1 };
        if st.is_finite() && q & 0b11111 == 0 {
            let k = st * 0.00341802 + 149.0;
            if (150.0..=380.0).contains(&k) {
                n += 1;
                sum += k;
            }
        }
    }
    assert_eq!(n, 12022);
    let out = go(&d, json!({"tool": "surfaceTemperature", "input": ds(), "units": "celsius", "options": {"scaling": "landsatC2"}}), &[("input", &f)]).unwrap();
    let b = &out.stats["bands"][0];
    assert_eq!(b["valid"], json!(n));
    assert!((b["mean"].as_f64().unwrap() - (sum / n as f64 - 273.15)).abs() < 1e-3, "{}", b["mean"]);
    assert!(out.stats["maskedPixels"].as_u64().unwrap() > 19000);
    // Landsat NDVI uses SR_B5/SR_B4 with the Collection 2 reflectance scaling.
    let out = go(
        &d,
        json!({"tool": "index", "input": ds(), "index": "ndvi", "options": {"scaling": "landsatC2"}}),
        &[("input", &f)],
    )
    .unwrap();
    assert_eq!(out.stats["sensor"], "Landsat 8/9 (Collection 2 Level-2)");
    let (_, w, _, nv) = read(&out.path);
    let i = (0..nv[0].len()).find(|i| nv[0][*i].is_finite()).unwrap();
    let (r, ni) = (src[0][i] * 0.0000275 - 0.2, src[1][i] * 0.0000275 - 0.2);
    assert!((nv[0][i] - (ni - r) / (ni + r)).abs() < 1e-5, "pixel {} of row width {w}", i);
}

// ------------------------------------------------------------------ EO-07 change and time series

#[test]
fn change_between_dates_and_series_with_gaps() {
    let d = tmp("eo7");
    let (a, b) = (fixture("s2_firenze_2025-06-13.tif"), fixture("s2_firenze_2025-08-22.tif"));
    let na = go(&d, json!({"tool": "index", "input": ds(), "index": "ndvi"}), &[("input", &a)]).unwrap();
    let nb = go(&d, json!({"tool": "index", "input": ds(), "index": "ndvi"}), &[("input", &b)]).unwrap();
    let lf =
        |o: &RunOutput, n: &str| LayerFile { path: o.path.clone(), layer: "raster".into(), label: n.into() };
    let out = go(
        &d,
        json!({"tool": "change", "before": ds(), "after": ds(), "method": "difference", "threshold": 0.1}),
        &[("before", &lf(&na, "june")), ("after", &lf(&nb, "august"))],
    )
    .unwrap();
    let (oa, _) = s2_oracle("s2_firenze_2025-06-13.tif");
    let (ob, _) = s2_oracle("s2_firenze_2025-08-22.tif");
    let (_, _, _, cv) = read(&out.path);
    let mut gaps = 0;
    for i in 0..oa.len() {
        let want = ob[i] - oa[i];
        assert!(same(cv[0][i], want, 2e-6), "pixel {i}: {} vs {want}", cv[0][i]);
        if want.is_finite() {
            let class = if want >= 0.1 {
                1.0
            } else if want <= -0.1 {
                -1.0
            } else {
                0.0
            };
            assert_eq!(cv[1][i], class);
        }
        if oa[i].is_finite() != ob[i].is_finite() {
            gaps += 1;
        }
    }
    assert_eq!(out.stats["gapPixels"], json!(gaps), "cloud in one date only is a gap, not a change");
    assert!(gaps > 6000, "the August clouds leave gaps: {gaps}");

    // A pixel valid on one date and masked on the other becomes a gap in the series.
    let w = 288;
    let i = (0..oa.len())
        .find(|i| oa[*i].is_finite() != ob[*i].is_finite())
        .expect("a pixel cloudy on one date only");
    let (clear, june_clear) = if oa[i].is_finite() { (oa[i], true) } else { (ob[i], false) };
    let (col, row) = (i % w, i / w);
    let (x, y) = (679850.0 + (col as f64 + 0.5) * 10.0, 4849950.0 - (row as f64 + 0.5) * 10.0);
    let t = solvor_workspace_data::crs::Transformer::new("EPSG:32632", "EPSG:4326", None).unwrap();
    let (lon, lat) = t.point(x, y).unwrap();
    let out = go(
        &d,
        json!({"tool": "timeSeries", "inputs": [ds(), ds()], "at": [lon, lat], "index": "ndvi", "dates": ["2025-08-22T10:16:35Z", "2025-06-13T10:20:31Z"]}),
        &[("a", &b), ("b", &a)],
    )
    .unwrap();
    let s = out.stats["series"].as_array().unwrap();
    assert_eq!(s[0]["date"], "2025-06-13T10:20:31Z", "sorted by date");
    let (ok, gap) = if june_clear { (&s[0], &s[1]) } else { (&s[1], &s[0]) };
    assert!((ok["value"].as_f64().unwrap() - clear).abs() < 1e-6);
    assert!(gap["value"].is_null());
    assert_eq!(gap["status"], "masked", "the gap says why: the cloud mask");
    assert_eq!(out.stats["gaps"], 1);
    // The multi-date filter leaves September out.
    let out = go(
        &d,
        json!({"tool": "timeSeries", "inputs": [ds(), ds()], "at": [lon, lat], "index": "ndvi", "dates": ["2025-06-13T10:20:31Z", "2025-08-22T10:16:35Z"], "from": "2025-06-01", "to": "2025-07-01"}),
        &[("a", &a), ("b", &b)],
    )
    .unwrap();
    assert_eq!(out.stats["series"].as_array().unwrap().len(), 1);
    assert_eq!(out.stats["filteredOut"], 1);
}

// ------------------------------------------------------------------ EO-04 georeferencing

#[test]
fn georeference_a_scan_from_control_points() {
    let d = tmp("georef");
    let src = Dataset::open(PathBuf::from(ROOT).join("s2_firenze_2025-06-13_tci.tif")).unwrap();
    let gt = src.geo_transform().unwrap();
    let (w, h) = src.raster_size();
    // The "scan": the same pixels without any georeferencing.
    let scan_path = d.join("scan.tif");
    {
        let drv = DriverManager::get_driver_by_name("GTiff").unwrap();
        let s = drv.create_with_band_type::<u8, _>(&scan_path, w, h, 3).unwrap();
        for b in 1..=3 {
            let mut buf = src.rasterband(b).unwrap().read_as::<u8>((0, 0), (w, h), (w, h), None).unwrap();
            s.rasterband(b).unwrap().write((0, 0), (w, h), &mut buf).unwrap();
        }
    }
    let crs = solvor_workspace_data::crs::identify(&src.spatial_ref().unwrap());
    let crs = format!("EPSG:{}", crs.epsg.unwrap());
    let at = |p: f64, l: f64| json!({"pixel": p, "line": l, "x": gt[0] + p * gt[1], "y": gt[3] + l * gt[5]});
    let gcps = json!([at(10.0, 10.0), at(270.0, 15.0), at(20.0, 220.0), at(260.0, 210.0), at(140.0, 120.0)]);
    let scan = LayerFile { path: scan_path, layer: "raster".into(), label: "scan".into() };
    let out = go(
        &d,
        json!({"tool": "georeference", "input": ds(), "gcps": gcps, "gcpCrs": crs}),
        &[("input", &scan)],
    )
    .unwrap();
    let fit = &out.stats["fit"];
    assert!(fit["rmseM"].as_f64().unwrap() < 1e-6);
    assert_eq!(fit["redundancy"], 2);
    let (ogt, ow, oh, _) = read(&out.path);
    assert!((ogt[0] - gt[0]).abs() < gt[1] && (ogt[3] - gt[3]).abs() < gt[1], "{ogt:?} vs {gt:?}");
    assert!((ogt[1] - gt[1]).abs() / gt[1] < 0.01);
    assert!((ow as i64 - w as i64).abs() <= 2 && (oh as i64 - h as i64).abs() <= 2);
    // Too few and collinear controls are refused with readable codes.
    let two = json!([at(0.0, 0.0), at(10.0, 10.0)]);
    let e = go(
        &d,
        json!({"tool": "georeference", "input": ds(), "gcps": two, "gcpCrs": crs}),
        &[("input", &scan)],
    )
    .unwrap_err();
    assert_eq!(e.code, "insufficient_controls");
    let line = json!([at(0.0, 0.0), at(50.0, 50.0), at(100.0, 100.0), at(150.0, 150.0)]);
    let e = go(
        &d,
        json!({"tool": "georeference", "input": ds(), "gcps": line, "gcpCrs": crs}),
        &[("input", &scan)],
    )
    .unwrap_err();
    assert_eq!(e.code, "ill_conditioned");
    // A preview is limited in size.
    let out = go(
        &d,
        json!({"tool": "georeference", "input": ds(), "gcps": gcps, "gcpCrs": crs, "maxSize": 64}),
        &[("input", &scan)],
    )
    .unwrap();
    let (_, pw, ph, _) = read(&out.path);
    assert!(pw.max(ph) <= 64);
}
