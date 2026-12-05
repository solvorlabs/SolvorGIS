//! Analysis engine against small independent answers (ANALYSIS-01..03): every expected value
//! below is computed by hand or with a closed formula, not by the engine.

use std::path::{Path, PathBuf};

use gdal::{
    Dataset, DriverManager,
    spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef},
    vector::{Feature, FieldValue, Geometry, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
};
use serde_json::{Value, json};
use solvor_workspace_data::analysis::{
    AnalysisSpec, Ctx, InputRef, JobError, LayerFile, Options, RunOutput, WorkerJob, run,
};

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solvor-analysis-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Write a one-layer GeoPackage: fields (name, type) and rows (WKT, values).
fn layer(
    dir: &Path,
    name: &str,
    epsg: u32,
    fields: &[(&str, OGRFieldType::Type)],
    rows: &[(&str, Vec<Value>)],
) -> LayerFile {
    let path = dir.join(format!("{name}.gpkg"));
    let drv = DriverManager::get_driver_by_name("GPKG").unwrap();
    let mut ds = drv.create_vector_only(&path).unwrap();
    let mut srs = SpatialRef::from_epsg(epsg).unwrap();
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let lyr = ds
        .create_layer(LayerOptions {
            name,
            srs: Some(&srs),
            ty: OGRwkbGeometryType::wkbUnknown,
            options: None,
        })
        .unwrap();
    lyr.create_defn_fields(fields).unwrap();
    for (wkt, vals) in rows {
        let mut f = Feature::new(lyr.defn()).unwrap();
        f.set_geometry(Geometry::from_wkt(wkt).unwrap()).unwrap();
        for (i, v) in vals.iter().enumerate() {
            match v {
                Value::Null => {}
                Value::String(s) => f.set_field_string(i, s).unwrap(),
                Value::Number(n) if n.is_i64() => f.set_field_integer64(i, n.as_i64().unwrap()).unwrap(),
                Value::Number(n) => f.set_field_double(i, n.as_f64().unwrap()).unwrap(),
                other => panic!("unsupported {other}"),
            }
        }
        f.create(&lyr).unwrap();
    }
    LayerFile { path, layer: name.into(), label: name.into() }
}

fn spec(v: Value) -> AnalysisSpec {
    serde_json::from_value(v).unwrap()
}

#[allow(clippy::result_large_err)] // mirrors the engine's failure-only error type
fn go(dir: &Path, s: AnalysisSpec, inputs: &[(&str, &LayerFile)]) -> Result<RunOutput, JobError> {
    let job = WorkerJob {
        resources: Default::default(),
        spec: s,
        inputs: inputs.iter().map(|(k, v)| (k.to_string(), (*v).clone())).collect(),
        output_dir: dir.join(format!("out-{}", ulid::Ulid::generate())),
        scratch_budget: 1 << 30,
    };
    run(&job, &mut Ctx::quiet(dir.to_path_buf()))
}

fn dsref() -> Value {
    json!({"kind": "dataset", "id": "x"})
}

/// Read a result: (geometry in `epsg`, properties) per feature.
fn rows(out: &RunOutput, epsg: Option<u32>) -> Vec<(Option<Geometry>, serde_json::Map<String, Value>)> {
    let ds = Dataset::open(&out.path).unwrap();
    let mut l = ds.layer_by_name(&out.layer).unwrap();
    let ct = epsg.map(|e| {
        let mut src = l.spatial_ref().unwrap();
        src.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        let mut dst = SpatialRef::from_epsg(e).unwrap();
        dst.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        CoordTransform::new(&src, &dst).unwrap()
    });
    let names: Vec<String> = out.fields.iter().map(|f| f.name.clone()).collect();
    l.features()
        .map(|f| {
            let g = f.geometry().map(|g| {
                let mut g = g.clone();
                if let Some(ct) = &ct {
                    g.transform_inplace(ct).unwrap();
                }
                g
            });
            let mut m = serde_json::Map::new();
            for (i, n) in names.iter().enumerate() {
                let v = match f.field(i).unwrap() {
                    None => Value::Null,
                    Some(FieldValue::IntegerValue(x)) => json!(x),
                    Some(FieldValue::Integer64Value(x)) => json!(x),
                    Some(FieldValue::RealValue(x)) => json!(x),
                    Some(FieldValue::StringValue(s)) => json!(s),
                    Some(other) => json!(format!("{other:?}")),
                };
                m.insert(n.clone(), v);
            }
            (g, m)
        })
        .collect()
}

const STR: OGRFieldType::Type = OGRFieldType::OFTString;
const INT: OGRFieldType::Type = OGRFieldType::OFTInteger64;
const REAL: OGRFieldType::Type = OGRFieldType::OFTReal;

fn sq(x0: f64, y0: f64, s: f64) -> String {
    format!("POLYGON(({x0} {y0},{x1} {y0},{x1} {y1},{x0} {y1},{x0} {y0}))", x1 = x0 + s, y1 = y0 + s)
}

#[test]
fn buffer_distance_and_area() {
    let d = tmp("buffer");
    let pts = layer(&d, "pts", 4326, &[("name", STR)], &[("POINT(4.36 52.01)", vec![json!("a")])]);
    let out = go(
        &d,
        spec(json!({"tool": "buffer", "input": dsref(), "distanceM": 100.0, "segments": 64})),
        &[("input", &pts)],
    )
    .unwrap();
    assert_eq!(out.feature_count, 1);
    assert_eq!(out.crs, "EPSG:4326");
    let r = rows(&out, Some(32631));
    let g = r[0].0.as_ref().unwrap();
    // Regular 256-gon of radius 100 m: area = n/2 · r² · sin(2π/n).
    let n = 256.0f64;
    let want = n / 2.0 * 100.0f64.powi(2) * (2.0 * std::f64::consts::PI / n).sin();
    assert!((g.area() - want).abs() / want < 1e-3, "area {} vs {want}", g.area());
    let e = g.envelope();
    assert!(((e.MaxX - e.MinX) - 200.0).abs() < 0.5, "width {}", e.MaxX - e.MinX);
    assert_eq!(r[0].1["name"], json!("a"));
    assert_eq!(out.working_crs, "EPSG:32631");
    // Dissolved buffers of two touching points: one feature, count 2, area below the sum.
    let two = layer(&d, "two", 4326, &[], &[("POINT(4.36 52.01)", vec![]), ("POINT(4.3610 52.01)", vec![])]);
    let out = go(
        &d,
        spec(json!({"tool": "buffer", "input": dsref(), "distanceM": 100.0, "dissolve": true})),
        &[("input", &two)],
    )
    .unwrap();
    let r = rows(&out, Some(32631));
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].1["count"], json!(2));
    assert!(r[0].0.as_ref().unwrap().area() < 2.0 * want);
}

#[test]
fn dissolve_groups_and_aggregates() {
    let d = tmp("dissolve");
    let l = layer(
        &d,
        "parcels",
        28992,
        &[("class", STR), ("value", REAL)],
        &[
            (&sq(0.0, 0.0, 10.0), vec![json!("a"), json!(1.5)]),
            (&sq(10.0, 0.0, 10.0), vec![json!("a"), json!(2.5)]),
            (&sq(0.0, 20.0, 10.0), vec![json!("b"), json!(4.0)]),
            (&sq(30.0, 20.0, 10.0), vec![json!("b"), Value::Null]),
        ],
    );
    let out = go(
        &d,
        spec(json!({"tool": "dissolve", "input": dsref(), "by": ["class"], "aggregates": [{"field": "value", "fn": "sum"}, {"field": "value", "fn": "mean"}]})),
        &[("input", &l)],
    )
    .unwrap();
    let mut r = rows(&out, None);
    r.sort_by(|a, b| a.1["class"].as_str().cmp(&b.1["class"].as_str()));
    assert_eq!(r.len(), 2);
    let a = &r[0];
    assert_eq!(a.1["count"], json!(2));
    assert!(
        (a.0.as_ref().unwrap().area() - 200.0).abs() < 1e-6,
        "adjacent squares merge into one 200 m² polygon"
    );
    assert_eq!(a.1["sum_value"], json!(4.0));
    assert_eq!(a.1["mean_value"], json!(2.0));
    let b = &r[1];
    assert_eq!(b.1["mean_value"], json!(4.0), "NULLs are ignored by mean");
    assert_eq!(b.0.as_ref().unwrap().geometry_count(), 2, "separate squares stay a multipolygon");
}

#[test]
fn clip_lengths_areas_and_collapse_choice() {
    let d = tmp("clip");
    let clip = layer(&d, "clip", 28992, &[], &[(&sq(0.0, 0.0, 10.0), vec![])]);
    let lines = layer(
        &d,
        "lines",
        28992,
        &[("id", INT)],
        &[
            ("LINESTRING(-5 5,15 5)", vec![json!(1)]),
            ("LINESTRING(2 2,3 3)", vec![json!(2)]),
            ("LINESTRING(20 20,30 30)", vec![json!(3)]),
        ],
    );
    let out = go(
        &d,
        spec(json!({"tool": "clip", "input": dsref(), "clip": dsref()})),
        &[("input", &lines), ("clip", &clip)],
    )
    .unwrap();
    let r = rows(&out, None);
    assert_eq!(r.len(), 2);
    let crossing = r.iter().find(|x| x.1["id"] == json!(1)).unwrap();
    assert!((crossing.0.as_ref().unwrap().length() - 10.0).abs() < 1e-9);
    assert_eq!(out.stats["outside"], json!(1));
    assert_eq!(out.stats["inside"], json!(1));
    // A polygon sharing only the clip's edge collapses to a line: ask, then follow the choice.
    let polys =
        layer(&d, "polys", 28992, &[], &[(&sq(5.0, 5.0, 10.0), vec![]), (&sq(10.0, 0.0, 5.0), vec![])]);
    let e = go(
        &d,
        spec(json!({"tool": "clip", "input": dsref(), "clip": dsref()})),
        &[("input", &polys), ("clip", &clip)],
    )
    .unwrap_err();
    assert_eq!(e.code, "choice_required");
    assert_eq!(e.param.as_deref(), Some("options.collapse"));
    let out = go(
        &d,
        spec(json!({"tool": "clip", "input": dsref(), "clip": dsref(), "options": {"collapse": "drop"}})),
        &[("input", &polys), ("clip", &clip)],
    )
    .unwrap();
    let r = rows(&out, None);
    assert_eq!(r.len(), 1);
    assert!((r[0].0.as_ref().unwrap().area() - 25.0).abs() < 1e-9);
}

#[test]
fn intersection_difference_holes_and_overlay_union() {
    let d = tmp("overlay");
    let a = layer(&d, "a", 28992, &[("name", STR)], &[(&sq(0.0, 0.0, 10.0), vec![json!("A")])]);
    let b = layer(&d, "b", 28992, &[("name", STR)], &[(&sq(5.0, 5.0, 10.0), vec![json!("B")])]);
    let out = go(
        &d,
        spec(json!({"tool": "intersection", "input": dsref(), "overlay": dsref()})),
        &[("input", &a), ("overlay", &b)],
    )
    .unwrap();
    let r = rows(&out, None);
    assert_eq!(r.len(), 1);
    assert!((r[0].0.as_ref().unwrap().area() - 25.0).abs() < 1e-9);
    assert_eq!(r[0].1["name"], json!("A"));
    assert_eq!(r[0].1["j_name"], json!("B"));
    // Difference with an inner square: one polygon with one hole.
    let inner = layer(&d, "inner", 28992, &[], &[(&sq(3.0, 3.0, 4.0), vec![])]);
    let out = go(
        &d,
        spec(json!({"tool": "difference", "input": dsref(), "overlay": dsref()})),
        &[("input", &a), ("overlay", &inner)],
    )
    .unwrap();
    let r = rows(&out, None);
    let g = r[0].0.as_ref().unwrap();
    assert!((g.area() - 84.0).abs() < 1e-9);
    assert_eq!(g.geometry_count(), 2, "exterior ring + one interior ring");
    // Union overlay: overlap, A-only and B-only pieces with the right attributes.
    let out = go(
        &d,
        spec(json!({"tool": "overlay", "input": dsref(), "overlay": dsref(), "mode": "union"})),
        &[("input", &a), ("overlay", &b)],
    )
    .unwrap();
    let r = rows(&out, None);
    assert_eq!(r.len(), 3);
    let total: f64 = r.iter().map(|x| x.0.as_ref().unwrap().area()).sum();
    assert!((total - 175.0).abs() < 1e-9);
    let only_b = r.iter().find(|x| x.1["name"].is_null()).unwrap();
    assert_eq!(only_b.1["j_name"], json!("B"));
    assert!((only_b.0.as_ref().unwrap().area() - 75.0).abs() < 1e-9);
    // Touching-only pairs are a dimensional collapse for an intersection.
    let t = layer(&d, "t", 28992, &[], &[(&sq(10.0, 0.0, 10.0), vec![])]);
    let e = go(
        &d,
        spec(json!({"tool": "intersection", "input": dsref(), "overlay": dsref()})),
        &[("input", &a), ("overlay", &t)],
    )
    .unwrap_err();
    assert_eq!(e.code, "choice_required");
}

#[test]
fn point_in_polygon_boundary_rule_and_summary() {
    let d = tmp("pip");
    let polys = layer(
        &d,
        "zones",
        28992,
        &[("zone", STR)],
        &[
            (&sq(0.0, 0.0, 10.0), vec![json!("Z1")]),
            ("POLYGON((30 10,30 0,20 0,20 10,30 10))", vec![json!("Z2")]),
            ("POLYGON((40 40,60 40,60 60,40 60,40 40),(45 45,45 55,55 55,55 45,45 45))", vec![json!("Z3")]),
        ],
    );
    let pts = layer(
        &d,
        "pts",
        28992,
        &[("id", INT)],
        &[
            ("POINT(5 5)", vec![json!(1)]),
            ("POINT(10 5)", vec![json!(2)]),
            ("POINT(25 5)", vec![json!(3)]),
            ("POINT(50 50)", vec![json!(4)]),
            ("POINT(42 42)", vec![json!(5)]),
        ],
    );
    let e = go(
        &d,
        spec(json!({"tool": "pointInPolygon", "points": dsref(), "polygons": dsref()})),
        &[("points", &pts), ("polygons", &polys)],
    )
    .unwrap_err();
    assert_eq!((e.code.as_str(), e.param.as_deref()), ("choice_required", Some("options.boundary")));
    let out = go(
        &d,
        spec(json!({"tool": "pointInPolygon", "points": dsref(), "polygons": dsref(), "options": {"boundary": "include"}})),
        &[("points", &pts), ("polygons", &polys)],
    )
    .unwrap();
    let r = rows(&out, None);
    let zone = |id: i64| r.iter().find(|x| x.1["id"] == json!(id)).unwrap().1["j_zone"].clone();
    assert_eq!(zone(1), json!("Z1"));
    assert_eq!(zone(2), json!("Z1"), "boundary point counted inside under 'include'");
    assert_eq!(zone(3), json!("Z2"));
    assert_eq!(zone(4), Value::Null);
    assert_eq!(zone(5), json!("Z3"));
    let out = go(
        &d,
        spec(json!({"tool": "pointInPolygon", "points": dsref(), "polygons": dsref(), "summary": true, "options": {"boundary": "exclude"}})),
        &[("points", &pts), ("polygons", &polys)],
    )
    .unwrap();
    let r = rows(&out, None);
    let count = |z: &str| r.iter().find(|x| x.1["zone"] == json!(z)).unwrap().1["point_count"].clone();
    assert_eq!(count("Z1"), json!(1));
    assert_eq!(count("Z2"), json!(1));
    assert_eq!(count("Z3"), json!(1));
}

#[test]
fn spatial_join_cardinality_and_keys() {
    let d = tmp("sjoin");
    let targets = layer(
        &d,
        "blocks",
        28992,
        &[("block", STR)],
        &[(&sq(0.0, 0.0, 10.0), vec![json!("B1")]), (&sq(100.0, 0.0, 10.0), vec![json!("B2")])],
    );
    // Two districts overlap B1: 70 % in D1, 30 % in D2.
    let districts = layer(
        &d,
        "districts",
        28992,
        &[("district", STR), ("pop", INT)],
        &[
            (&sq(-10.0, -10.0, 17.0), vec![json!("D1"), json!(10)]),
            (&sq(7.0, -5.0, 20.0), vec![json!("D2"), json!(20)]),
        ],
    );
    let base = json!({"tool": "spatialJoin", "target": dsref(), "join": dsref(), "predicate": "intersects"});
    let mut one = base.clone();
    one["cardinality"] = json!("oneToOne");
    let out = go(&d, spec(one), &[("target", &targets), ("join", &districts)]).unwrap();
    let r = rows(&out, None);
    assert_eq!(r.len(), 2, "unmatched target kept by default");
    assert_eq!(r.iter().find(|x| x.1["block"] == json!("B1")).unwrap().1["j_district"], json!("D1"));
    assert_eq!(out.stats["multiMatched"], json!(1));
    let mut many = base.clone();
    many["cardinality"] = json!("oneToMany");
    many["keepUnmatched"] = json!(false);
    let out = go(&d, spec(many), &[("target", &targets), ("join", &districts)]).unwrap();
    assert_eq!(out.feature_count, 2);
    let mut sum = base.clone();
    sum["cardinality"] = json!("summary");
    sum["aggregates"] = json!([{"field": "pop", "fn": "sum"}]);
    let out = go(&d, spec(sum), &[("target", &targets), ("join", &districts)]).unwrap();
    let r = rows(&out, None);
    let b1 = r.iter().find(|x| x.1["block"] == json!("B1")).unwrap();
    assert_eq!(b1.1["join_count"], json!(2));
    assert_eq!(b1.1["j_sum_pop"], json!(30.0));
}

#[test]
fn attribute_join_nulls_types_and_duplicates() {
    let d = tmp("ajoin");
    let t = layer(
        &d,
        "t",
        28992,
        &[("code", STR)],
        &[
            ("POINT(0 0)", vec![json!("5")]),
            ("POINT(1 1)", vec![json!("7")]),
            ("POINT(2 2)", vec![Value::Null]),
            ("POINT(3 3)", vec![json!("9")]),
        ],
    );
    let j = layer(
        &d,
        "j",
        28992,
        &[("code", INT), ("label", STR)],
        &[
            ("POINT(0 0)", vec![json!(5), json!("five")]),
            ("POINT(0 0)", vec![json!(7), json!("seven")]),
            ("POINT(0 0)", vec![json!(7), json!("sept")]),
            ("POINT(0 0)", vec![Value::Null, json!("none")]),
        ],
    );
    let s = json!({"tool": "attributeJoin", "target": dsref(), "join": dsref(), "targetKey": "code", "joinKey": "code"});
    let e = go(&d, spec(s.clone()), &[("target", &t), ("join", &j)]).unwrap_err();
    assert_eq!(e.param.as_deref(), Some("options.duplicates"));
    let mut first = s.clone();
    first["options"] = json!({"duplicates": "first"});
    let out = go(&d, spec(first), &[("target", &t), ("join", &j)]).unwrap();
    let r = rows(&out, None);
    assert_eq!(r.len(), 4);
    let label = |c: Value| r.iter().find(|x| x.1["code"] == c).unwrap().1["j_label"].clone();
    assert_eq!(label(json!("5")), json!("five"), "text '5' matches integer 5");
    assert_eq!(label(json!("7")), json!("seven"), "first (lowest id) of the duplicates");
    assert_eq!(label(Value::Null), Value::Null, "NULL keys never match");
    assert_eq!(out.stats["matched"], json!(2));
    let mut all = s;
    all["options"] = json!({"duplicates": "all"});
    all["keepUnmatched"] = json!(false);
    let out = go(&d, spec(all), &[("target", &t), ("join", &j)]).unwrap();
    assert_eq!(out.feature_count, 3);
}

#[test]
fn nearest_is_geodesic_at_high_latitude_and_proximity_counts() {
    let d = tmp("nearest");
    // At 80° N one degree of longitude is short: B is nearer to A than C although its degree
    // offset is larger. Planar degrees would pick C.
    let a = layer(&d, "a", 4326, &[("id", STR)], &[("POINT(10 80)", vec![json!("A")])]);
    let near = layer(
        &d,
        "near",
        4326,
        &[("id", STR)],
        &[("POINT(10.08 80)", vec![json!("B")]), ("POINT(10 80.02)", vec![json!("C")])],
    );
    let out = go(
        &d,
        spec(json!({"tool": "nearest", "input": dsref(), "near": dsref(), "k": 2})),
        &[("input", &a), ("near", &near)],
    )
    .unwrap();
    let r = rows(&out, None);
    let first = r.iter().find(|x| x.1["rank"] == json!(1)).unwrap();
    assert_eq!(first.1["j_id"], json!("B"));
    // Independent check: arc along the parallel, N·cos φ·Δλ (equal to the geodesic within mm here).
    let (a_, e2) = (6_378_137.0f64, 0.006_694_379_990_14f64);
    let phi = 80f64.to_radians();
    let n = a_ / (1.0 - e2 * phi.sin().powi(2)).sqrt();
    let want = n * phi.cos() * 0.08f64.to_radians();
    let got = first.1["distance_m"].as_f64().unwrap();
    assert!((got - want).abs() < 0.5, "{got} vs {want}");
    // Meridian arc for C: M·Δφ with M = a(1−e²)/(1−e² sin²φ)^1.5.
    let m = a_ * (1.0 - e2) / (1.0 - e2 * phi.sin().powi(2)).powf(1.5);
    let second = r.iter().find(|x| x.1["rank"] == json!(2)).unwrap();
    assert!((second.1["distance_m"].as_f64().unwrap() - m * 0.02f64.to_radians()).abs() < 1.0);
    assert!(out.stats["distanceMethod"].as_str().unwrap().contains("geodesic"));
    // Proximity in a projected CRS: points at 3, 4 and 50 m from the origin.
    let o = layer(&d, "o", 28992, &[], &[("POINT(0 0)", vec![])]);
    let p = layer(
        &d,
        "p",
        28992,
        &[],
        &[("POINT(3 0)", vec![]), ("POINT(0 4)", vec![]), ("POINT(50 0)", vec![])],
    );
    let out = go(
        &d,
        spec(json!({"tool": "proximity", "input": dsref(), "near": dsref(), "distanceM": 10.0})),
        &[("input", &o), ("near", &p)],
    )
    .unwrap();
    let r = rows(&out, None);
    assert_eq!(r[0].1["near_count"], json!(2));
    assert!((r[0].1["nearest_m"].as_f64().unwrap() - 3.0).abs() < 0.01);
}

#[test]
fn centroids_and_point_on_surface() {
    let d = tmp("centroid");
    let l = layer(
        &d,
        "shapes",
        28992,
        &[],
        &[(&sq(0.0, 0.0, 10.0), vec![]), ("POLYGON((0 0,10 0,10 2,2 2,2 10,0 10,0 0))", vec![])],
    );
    let out = go(&d, spec(json!({"tool": "centroid", "input": dsref()})), &[("input", &l)]).unwrap();
    let r = rows(&out, None);
    let (x, y, _) = r[0].0.as_ref().unwrap().get_point(0);
    assert!((x - 5.0).abs() < 1e-9 && (y - 5.0).abs() < 1e-9);
    // L-shape: area-weighted centroid lies outside the shape; point on surface is inside.
    let shape = Geometry::from_wkt("POLYGON((0 0,10 0,10 2,2 2,2 10,0 10,0 0))").unwrap();
    assert!(!shape.contains(r[1].0.as_ref().unwrap()));
    let out = go(&d, spec(json!({"tool": "centroid", "input": dsref(), "inside": true})), &[("input", &l)])
        .unwrap();
    let r = rows(&out, None);
    assert!(shape.contains(r[1].0.as_ref().unwrap()));
}

#[test]
fn dbscan_labels_through_the_engine() {
    let d = tmp("dbscan");
    let mut rows_in = Vec::new();
    for i in 0..5 {
        rows_in.push((format!("POINT({} 0)", i as f64 * 2.0), vec![]));
    }
    for i in 0..5 {
        rows_in.push((format!("POINT({} 100)", i as f64 * 2.0), vec![]));
    }
    rows_in.push(("POINT(500 500)".to_string(), vec![]));
    let refs: Vec<(&str, Vec<Value>)> = rows_in.iter().map(|(w, v)| (w.as_str(), v.clone())).collect();
    let l = layer(&d, "pts", 28992, &[], &refs);
    let out = go(
        &d,
        spec(json!({"tool": "dbscan", "input": dsref(), "epsM": 2.5, "minPoints": 3, "tileM": 50.0})),
        &[("input", &l)],
    )
    .unwrap();
    assert_eq!(out.stats["clusters"], json!(2));
    assert_eq!(out.stats["noise"], json!(1));
    assert!(out.stats["partitions"].as_u64().unwrap() > 1);
}

#[test]
fn kernel_density_peak_integral_and_mask() {
    let d = tmp("kde");
    // One point at a cell centre (cells of 10 m aligned to multiples of 10): peak = 3/(π h²) per m².
    let p = layer(&d, "p", 28992, &[], &[("POINT(85005 446005)", vec![])]);
    let out = go(
        &d,
        spec(json!({"tool": "kde", "input": dsref(), "bandwidthM": 100.0, "cellM": 10.0})),
        &[("input", &p)],
    )
    .unwrap();
    assert_eq!(out.kind, "raster");
    let peak = 3.0 / (std::f64::consts::PI * 100.0f64.powi(2)) * 1.0e6;
    assert!(
        (out.stats["maxDensity"].as_f64().unwrap() - peak).abs() / peak < 0.01,
        "{} vs {peak}",
        out.stats["maxDensity"]
    );
    assert!(
        (out.stats["integral"].as_f64().unwrap() - 1.0).abs() < 0.01,
        "integral {}",
        out.stats["integral"]
    );
    // Mask: only the western half of the kernel.
    let mask = layer(
        &d,
        "mask",
        28992,
        &[],
        &[("POLYGON((84800 445800,85005 445800,85005 446200,84800 446200,84800 445800))", vec![])],
    );
    let out = go(
        &d,
        spec(json!({"tool": "kde", "input": dsref(), "bandwidthM": 100.0, "cellM": 10.0, "mask": dsref()})),
        &[("input", &p), ("mask", &mask)],
    )
    .unwrap();
    let integral = out.stats["integral"].as_f64().unwrap();
    assert!((integral - 0.5).abs() < 0.06, "half the kernel remains: {integral}");
    assert!(out.stats["maskedCells"].as_u64().unwrap() > 0);
    let ds = Dataset::open(&out.path).unwrap();
    assert_eq!(ds.rasterband(1).unwrap().no_data_value(), Some(-9999.0));
}

#[test]
fn invalid_input_geometry_asks_then_repairs() {
    let d = tmp("invalid");
    let bow = layer(&d, "bow", 28992, &[], &[("POLYGON((0 0,10 10,10 0,0 10,0 0))", vec![])]);
    let e = go(&d, spec(json!({"tool": "buffer", "input": dsref(), "distanceM": 1.0})), &[("input", &bow)])
        .unwrap_err();
    assert_eq!((e.code.as_str(), e.param.as_deref()), ("choice_required", Some("options.invalid")));
    let out = go(
        &d,
        spec(json!({"tool": "buffer", "input": dsref(), "distanceM": 1.0, "options": {"invalid": "repair"}})),
        &[("input", &bow)],
    )
    .unwrap();
    assert_eq!(out.stats["inputRepaired"], json!(1));
    let e = go(
        &d,
        spec(json!({"tool": "buffer", "input": dsref(), "distanceM": 1.0, "options": {"invalid": "fail"}})),
        &[("input", &bow)],
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_geometry");
}

#[test]
fn reproducible_digest_and_inputs_parse() {
    let d = tmp("digest");
    let l = layer(
        &d,
        "l",
        28992,
        &[("v", INT)],
        &[("POINT(0 0)", vec![json!(1)]), ("POINT(5 5)", vec![json!(2)])],
    );
    let s = spec(json!({"tool": "buffer", "input": dsref(), "distanceM": 3.0}));
    let a = go(&d, s.clone(), &[("input", &l)]).unwrap();
    let b = go(&d, s, &[("input", &l)]).unwrap();
    assert_eq!(a.digest, b.digest);
    let c = go(&d, spec(json!({"tool": "buffer", "input": dsref(), "distanceM": 3.1})), &[("input", &l)])
        .unwrap();
    assert_ne!(a.digest, c.digest);
    // Inputs round-trip through JSON with their kinds.
    let s = spec(
        json!({"tool": "clip", "input": {"kind": "public", "logicalId": "osm.roads"}, "clip": {"kind": "step", "step": 0}, "options": {"aoi": [4.3, 52.0, 4.4, 52.1]}}),
    );
    assert_eq!(s.tool.inputs()[1].1, &InputRef::Step { step: 0 });
    assert_eq!(s.options, Options { aoi: Some([4.3, 52.0, 4.4, 52.1]), ..Default::default() });
}
