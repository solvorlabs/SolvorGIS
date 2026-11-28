//! Long analytical job budgets, on the reference
//! machine. Ignored in routine test runs; tests/gates/release/budgets.py runs them with
//!
//!   cargo test --release -p solvor-workspace-data --test budgets -- --ignored --nocapture --test-threads 1
//!
//! and reads the `BUDGET {json}` lines they print:
//! - raster calculator on a pinned 50-million-cell grid (two 7,072 × 7,072 Float32 inputs): ≤ 120 s;
//! - indexed vector fixture: one million points joined to 400 zones (spatial join): ≤ 90 s;
//! - watershed kernels (fill, flow direction, accumulation) on a 4,000 × 4,000 synthetic DEM,
//!   recorded with no budget yet (kernel targets are set after measurement).
//!
//! Each runs three times (the minimum for long-run trials); inputs are deterministic.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use gdal::{
    DriverManager,
    raster::Buffer,
    spatial_ref::{AxisMappingStrategy, SpatialRef},
    vector::{Feature, Geometry, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
};
use serde_json::{Value, json};
use solvor_workspace_data::analysis::{AnalysisSpec, Ctx, LayerFile, WorkerJob, run};

const RUNS: usize = 3;

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solvor-budget-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn go(
    dir: &Path,
    s: Value,
    inputs: &[(&str, &LayerFile)],
) -> (f64, solvor_workspace_data::analysis::RunOutput) {
    let spec: AnalysisSpec = serde_json::from_value(s).unwrap();
    let job = WorkerJob {
        resources: Default::default(),
        spec,
        inputs: inputs.iter().map(|(k, v)| (k.to_string(), (*v).clone())).collect(),
        output_dir: dir.join(format!("out-{}", ulid::Ulid::generate())),
        scratch_budget: 64 << 30,
    };
    let t0 = Instant::now();
    let out =
        run(&job, &mut Ctx::quiet(dir.to_path_buf())).unwrap_or_else(|e| panic!("{}: {}", e.code, e.message));
    (t0.elapsed().as_secs_f64(), out)
}

fn report(name: &str, budget_s: Option<f64>, times: &[f64], detail: Value) {
    let mut s = times.to_vec();
    s.sort_by(f64::total_cmp);
    let median = s[s.len() / 2];
    let max = s[s.len() - 1];
    let line = json!({"name": name, "budgetSeconds": budget_s, "runs": times, "medianSeconds": median, "maxSeconds": max,
                      "withinBudget": budget_s.map(|b| max <= b), "detail": detail});
    println!("BUDGET {line}");
}

/// A deterministic Float32 GeoTIFF of `n × n` cells (tiled, compressed), written in row blocks.
fn grid(dir: &Path, name: &str, n: usize, f: impl Fn(usize, usize) -> f32) -> LayerFile {
    let path = dir.join(format!("{name}.tif"));
    let drv = DriverManager::get_driver_by_name("GTiff").unwrap();
    let opts =
        gdal::raster::RasterCreationOptions::from_iter(["TILED=YES", "COMPRESS=LZW", "BIGTIFF=IF_SAFER"]);
    let mut ds = drv.create_with_band_type_with_options::<f32, _>(&path, n, n, 1, &opts).unwrap();
    ds.set_geo_transform(&[120_000.0, 10.0, 0.0, 520_000.0, 0.0, -10.0]).unwrap();
    let mut srs = SpatialRef::from_epsg(28992).unwrap();
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    ds.set_spatial_ref(&srs).unwrap();
    let mut band = ds.rasterband(1).unwrap();
    band.set_no_data_value(Some(-9999.0)).unwrap();
    let rows = 512;
    let mut y = 0;
    while y < n {
        let h = rows.min(n - y);
        let mut data = Vec::with_capacity(n * h);
        for yy in y..y + h {
            for x in 0..n {
                data.push(f(x, yy));
            }
        }
        let mut buf = Buffer::new((n, h), data);
        band.write((0, y as isize), (n, h), &mut buf).unwrap();
        y += h;
    }
    LayerFile { path, layer: "raster".into(), label: name.into() }
}

#[test]
#[ignore = "release budget benchmark (tests/gates/release/budgets.py)"]
fn raster_calculator_on_50_million_cells() {
    let d = tmp("calc");
    let n = 7072; // 50,013,184 cells
    let t0 = Instant::now();
    let a = grid(&d, "a", n, |x, y| ((x * 7 + y * 13) % 1000) as f32 * 0.5);
    let b = grid(&d, "b", n, |x, y| if (x + y) % 97 == 0 { -9999.0 } else { 1.0 + ((x ^ y) % 50) as f32 });
    let prep = t0.elapsed().as_secs_f64();
    let dsr = json!({"kind": "dataset", "id": "x"});
    let mut times = vec![];
    let mut cells = 0u64;
    for _ in 0..RUNS {
        let (t, out) = go(
            &d,
            json!({"tool": "rasterCalc", "inputs": [dsr, dsr], "expression": "a * 2 + b"}),
            &[("a", &a), ("b", &b)],
        );
        times.push(t);
        let ds = gdal::Dataset::open(&out.path).unwrap();
        let (w, h) = ds.raster_size();
        cells = (w * h) as u64;
        // Spot check against the closed formula (a NoData input gives NoData).
        let band = ds.rasterband(1).unwrap();
        let v = band.read_as::<f32>((5, 3), (1, 1), (1, 1), None).unwrap().data()[0];
        let (x, y) = (5usize, 3usize);
        let expect = ((x * 7 + y * 13) % 1000) as f32 * 0.5 * 2.0 + 1.0 + ((x ^ y) % 50) as f32;
        assert!((v - expect).abs() < 1e-3, "{v} != {expect}");
    }
    assert_eq!(cells, 50_013_184);
    report(
        "rasterCalculator50MCells",
        Some(120.0),
        &times,
        json!({"cells": cells, "inputPrepSeconds": prep}),
    );
    let _ = std::fs::remove_dir_all(d);
}

#[test]
#[ignore = "release budget benchmark (tests/gates/release/budgets.py)"]
fn spatial_join_of_a_million_points() {
    let d = tmp("join");
    let drv = DriverManager::get_driver_by_name("GPKG").unwrap();
    let mut srs = SpatialRef::from_epsg(28992).unwrap();
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    // 1,000,000 points on a jittered grid over 20 km × 20 km.
    let t0 = Instant::now();
    let pts_path = d.join("points.gpkg");
    {
        let mut ds = drv.create_vector_only(&pts_path).unwrap();
        let mut tx = ds.start_transaction().unwrap();
        let lyr = tx
            .create_layer(LayerOptions {
                name: "points",
                srs: Some(&srs),
                ty: OGRwkbGeometryType::wkbPoint,
                options: None,
            })
            .unwrap();
        lyr.create_defn_fields(&[("v", OGRFieldType::OFTInteger)]).unwrap();
        for i in 0..1_000_000usize {
            let (gx, gy) = (i % 1000, i / 1000);
            let jx = ((i * 7919) % 17) as f64;
            let jy = ((i * 104_729) % 13) as f64;
            let mut f = Feature::new(lyr.defn()).unwrap();
            f.set_geometry(
                Geometry::from_wkt(&format!(
                    "POINT ({} {})",
                    100_000.0 + gx as f64 * 20.0 + jx,
                    400_000.0 + gy as f64 * 20.0 + jy
                ))
                .unwrap(),
            )
            .unwrap();
            f.set_field_integer(0, (i % 100) as i32).unwrap();
            f.create(&lyr).unwrap();
        }
        tx.commit().unwrap();
    }
    // 400 square zones (1 km) covering the area exactly.
    let zones_path = d.join("zones.gpkg");
    {
        let mut ds = drv.create_vector_only(&zones_path).unwrap();
        let lyr = ds
            .create_layer(LayerOptions {
                name: "zones",
                srs: Some(&srs),
                ty: OGRwkbGeometryType::wkbPolygon,
                options: None,
            })
            .unwrap();
        lyr.create_defn_fields(&[("zone", OGRFieldType::OFTInteger)]).unwrap();
        for zy in 0..20 {
            for zx in 0..20 {
                let (x0, y0) = (100_000.0 + zx as f64 * 1000.0, 400_000.0 + zy as f64 * 1000.0);
                let wkt = format!(
                    "POLYGON (({x0} {y0}, {x1} {y0}, {x1} {y1}, {x0} {y1}, {x0} {y0}))",
                    x1 = x0 + 1000.0,
                    y1 = y0 + 1000.0
                );
                let mut f = Feature::new(lyr.defn()).unwrap();
                f.set_geometry(Geometry::from_wkt(&wkt).unwrap()).unwrap();
                f.set_field_integer(0, zy * 20 + zx).unwrap();
                f.create(&lyr).unwrap();
            }
        }
    }
    let prep = t0.elapsed().as_secs_f64();
    let pts = LayerFile { path: pts_path, layer: "points".into(), label: "points".into() };
    let zones = LayerFile { path: zones_path, layer: "zones".into(), label: "zones".into() };
    let dsr = json!({"kind": "dataset", "id": "x"});
    let mut times = vec![];
    let mut features = Value::Null;
    for _ in 0..RUNS {
        let (t, out) = go(
            &d,
            json!({"tool": "pointInPolygon", "points": dsr, "polygons": dsr, "options": {"boundary": "include"}}),
            &[("points", &pts), ("polygons", &zones)],
        );
        times.push(t);
        features = json!(out.feature_count);
    }
    report(
        "pointInPolygon1MPointsBy400Zones",
        Some(90.0),
        &times,
        json!({"points": 1_000_000, "zones": 400, "outputFeatures": features, "inputPrepSeconds": prep}),
    );
    let _ = std::fs::remove_dir_all(d);
}

#[test]
#[ignore = "release budget benchmark (tests/gates/release/budgets.py)"]
fn watershed_kernels_on_16_million_cells() {
    let d = tmp("hydro");
    let n = 4000;
    // A tilted valley with noise: one main channel, deterministic.
    let dem = grid(&d, "dem", n, |x, y| {
        let cx = (x as f32 - n as f32 / 2.0).abs();
        100.0 + cx * 0.05 + (n - y) as f32 * 0.01 + ((x * 31 + y * 17) % 7) as f32 * 0.01
    });
    let dsr = json!({"kind": "dataset", "id": "x"});
    let mut out = serde_json::Map::new();
    for tool in ["fillSinks", "flowDirection", "flowAccumulation"] {
        let mut times = vec![];
        for _ in 0..RUNS {
            let (t, _) = go(
                &d,
                json!({"tool": tool, "input": dsr, "options": {"verticalUnits": "m"}}),
                &[("input", &dem)],
            );
            times.push(t);
        }
        out.insert(tool.into(), json!(times));
        report(&format!("{tool}16MCells"), None, &times, json!({"cells": n * n}));
    }
    let _ = std::fs::remove_dir_all(d);
}
