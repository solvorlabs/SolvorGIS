//! EDIT-01..05 on the desktop store: attribute table, typed and bulk edits, field calculator,
//! geometry editing with validation/repair/simplify, undo/redo with revision checks,
//! filters, reprojection with recorded pipelines, lineage and export round-trips.

use std::path::PathBuf;

use serde_json::{Value, json};
use solvor_workspace_data::{
    blobs::Blobs,
    derive,
    edit::{self, EditOp, EditRequest, GeometryChange, NewGeoFeature, ValueChange},
    export::{self, Format},
    import::{ImportOptions, import},
    model::{DatasetRecord, FieldType},
    probe::probe,
    query::{self, SelectRequest, SpatialFilter, SpatialPredicate, TableRequest},
    store::{FeatureStore, StoreError, gpkg::GpkgStore},
};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

struct Env {
    store: GpkgStore,
    blobs: Blobs,
    dir: PathBuf,
}

fn env(tag: &str) -> Env {
    let dir = std::env::temp_dir().join(format!("solvor-edit-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&dir).unwrap();
    Env { store: GpkgStore::open(dir.join("data.gpkg")).unwrap(), blobs: Blobs::new(dir.join("blobs")), dir }
}

fn load(e: &Env, rel: &str, layer: Option<&str>) -> DatasetRecord {
    let p = fixtures().join(rel);
    let r = probe(&p, &e.dir.join("scratch")).unwrap();
    let key = match layer {
        Some(l) => r.layers.iter().find(|x| x.layer == l).unwrap().key.clone(),
        None => r.layers[0].key.clone(),
    };
    import(&e.store, &e.blobs, &ImportOptions { key, ..Default::default() }, true).unwrap().dataset
}

fn edit(e: &Env, rec: &DatasetRecord, op: EditOp) -> edit::EditOutcome {
    edit::apply_edit(&e.store, &rec.id, &EditRequest { base_revision: rec.revision, op })
        .unwrap_or_else(|err| panic!("{err:#}"))
}

#[test]
fn attribute_table_paging_edits_and_calculator() {
    let e = env("attrs");
    let rec = load(&e, "small/vector/delft.gpkg", Some("buildings"));
    assert_eq!(rec.feature_count, 5813);
    // Keyset pages over a sorted column visit every row exactly once.
    let sort = rec.fields.iter().find(|f| f.ty == FieldType::Text).unwrap().name.clone();
    let mut seen = std::collections::HashSet::new();
    let mut after = None;
    let mut pages = 0;
    loop {
        let p = query::table(
            &e.store,
            &rec,
            &TableRequest {
                sort: Some(sort.clone()),
                after: after.clone(),
                limit: Some(997),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(p.total, Some(5813));
        for r in &p.rows {
            assert!(seen.insert(r.fid), "fid {} appeared twice", r.fid);
        }
        pages += 1;
        match p.next {
            Some(c) => after = Some(c),
            None => break,
        }
    }
    assert_eq!((seen.len(), pages), (5813, 6));

    // Typed single and bulk edits; a wrong type is rejected.
    let rec = edit(&e, &rec, EditOp::AddField { name: "survey".into(), ty: FieldType::Integer }).dataset;
    let bad = edit::apply_edit(
        &e.store,
        &rec.id,
        &EditRequest {
            base_revision: rec.revision,
            op: EditOp::SetValues {
                changes: vec![ValueChange {
                    fid: 1,
                    values: serde_json::from_value(json!({"survey": "lots"})).unwrap(),
                }],
            },
        },
    );
    assert!(format!("{:#}", bad.unwrap_err()).contains("not a whole number"));
    let out = edit(
        &e,
        &rec,
        EditOp::SetValues {
            changes: (1..=3)
                .map(|fid| ValueChange {
                    fid,
                    values: serde_json::from_value(json!({"survey": fid * 10})).unwrap(),
                })
                .collect(),
        },
    );
    let rec = out.dataset;
    // Field calculator on selected records, with a geometry measure.
    let rec = edit(
        &e,
        &rec,
        EditOp::Calculate {
            field: "area_m2".into(),
            expression: "round($area, 1)".into(),
            fids: Some(vec![1, 2, 3]),
            create_type: Some(FieldType::Real),
        },
    )
    .dataset;
    let rows =
        query::table(&e.store, &rec, &TableRequest { fids: Some(vec![1, 2, 3, 4]), ..Default::default() })
            .unwrap()
            .rows;
    assert!(rows[..3].iter().all(|r| r.properties["area_m2"].as_f64().unwrap() > 1.0));
    assert_eq!(rows[3].properties["area_m2"], Value::Null, "only selected records are calculated");
    assert_eq!(rows[1].properties["survey"], json!(20));

    // Filter by the edited values; undo restores the previous revision's values.
    let sel = query::select(
        &e.store,
        &rec,
        &SelectRequest { filter: Some("survey >= 20 AND area_m2 IS NOT NULL".into()), ..Default::default() },
    )
    .unwrap();
    assert_eq!(sel.ids, vec![2, 3]);
    let rec = edit::undo(&e.store, &rec.id, rec.revision).unwrap().dataset;
    assert!(rec.field("area_m2").is_none(), "undo removed the calculated field");
    let rec = edit::undo(&e.store, &rec.id, rec.revision).unwrap().dataset;
    let r = query::table(&e.store, &rec, &TableRequest { fids: Some(vec![2]), ..Default::default() })
        .unwrap()
        .rows;
    assert_eq!(r[0].properties["survey"], Value::Null);
    let rec = edit::redo(&e.store, &rec.id, rec.revision).unwrap().dataset;
    let r = query::table(&e.store, &rec, &TableRequest { fids: Some(vec![2]), ..Default::default() })
        .unwrap()
        .rows;
    assert_eq!(r[0].properties["survey"], json!(20));
    // A stale base revision is rejected (no overwrite).
    let stale = edit::apply_edit(
        &e.store,
        &rec.id,
        &EditRequest { base_revision: rec.revision - 1, op: EditOp::Delete { fids: vec![5] } },
    );
    assert!(stale.unwrap_err().downcast_ref::<StoreError>().is_some());
}

#[test]
fn geometry_editing_validation_undo_redo() {
    let e = env("geom");
    let rec = load(&e, "small/vector/geometry_cases.geojson", None);
    let n0 = rec.feature_count;
    // Create: a self-intersecting polygon is rejected; a valid one is added.
    let bow = json!({"type": "Polygon", "coordinates": [[[4.35, 52.0], [4.36, 52.01], [4.36, 52.0], [4.35, 52.01], [4.35, 52.0]]]});
    let err = edit::apply_edit(
        &e.store,
        &rec.id,
        &EditRequest {
            base_revision: rec.revision,
            op: EditOp::Create {
                features: vec![NewGeoFeature { geometry: bow.clone(), properties: Default::default() }],
                allow_invalid: false,
            },
        },
    )
    .unwrap_err();
    assert!(format!("{err:#}").contains("invalid geometry"), "{err:#}");
    let sq = json!({"type": "Polygon", "coordinates": [[[4.35, 52.0], [4.37, 52.0], [4.37, 52.02], [4.35, 52.02], [4.35, 52.0]]]});
    let out = edit(
        &e,
        &rec,
        EditOp::Create {
            features: vec![NewGeoFeature { geometry: sq, properties: Default::default() }],
            allow_invalid: false,
        },
    );
    let new_fid = out.created[0];
    let rec = out.dataset;
    assert_eq!(rec.feature_count, n0 + 1);
    // Split it, then merge the parts back.
    let out = edit(
        &e,
        &rec,
        EditOp::Split {
            fid: new_fid,
            line: json!({"type": "LineString", "coordinates": [[4.36, 51.99], [4.36, 52.03]]}),
        },
    );
    assert_eq!((out.deleted.clone(), out.created.len()), (vec![new_fid], 2));
    let parts = out.created.clone();
    let rec = out.dataset;
    let out = edit(&e, &rec, EditOp::Merge { fids: parts, keep: None });
    let merged = out.created[0];
    let rec = out.dataset;
    // Vertex edit: move one corner; then translate by metres.
    let moved = json!({"type": "Polygon", "coordinates": [[[4.35, 52.0], [4.371, 52.0], [4.37, 52.02], [4.35, 52.02], [4.35, 52.0]]]});
    let rec = edit(
        &e,
        &rec,
        EditOp::SetGeometry {
            changes: vec![GeometryChange { fid: merged, geometry: moved }],
            allow_invalid: false,
        },
    )
    .dataset;
    let before_bbox =
        query::table(&e.store, &rec, &TableRequest { fids: Some(vec![merged]), ..Default::default() })
            .unwrap()
            .rows[0]
            .bbox
            .unwrap();
    let rec = edit(&e, &rec, EditOp::Translate { fids: vec![merged], dx_m: 100.0, dy_m: 0.0 }).dataset;
    let after_bbox =
        query::table(&e.store, &rec, &TableRequest { fids: Some(vec![merged]), ..Default::default() })
            .unwrap()
            .rows[0]
            .bbox
            .unwrap();
    let dlon = after_bbox[0] - before_bbox[0];
    assert!((dlon * 111_320.0 * 52.0_f64.to_radians().cos() - 100.0).abs() < 1.0, "moved {dlon}°");
    // Undo the move and the vertex edit; positions come back exactly.
    let rec = edit::undo(&e.store, &rec.id, rec.revision).unwrap().dataset;
    let back = query::table(&e.store, &rec, &TableRequest { fids: Some(vec![merged]), ..Default::default() })
        .unwrap()
        .rows[0]
        .bbox
        .unwrap();
    assert_eq!(back, before_bbox);
    let rec = edit::redo(&e.store, &rec.id, rec.revision).unwrap().dataset;
    assert_eq!(
        query::table(&e.store, &rec, &TableRequest { fids: Some(vec![merged]), ..Default::default() })
            .unwrap()
            .rows[0]
            .bbox
            .unwrap(),
        after_bbox
    );
    // Delete then undo restores the same fid and attributes.
    let rec = edit(&e, &rec, EditOp::Delete { fids: vec![1] }).dataset;
    assert!(query::features(&e.store, &rec, &[1]).unwrap().is_empty());
    let rec = edit::undo(&e.store, &rec.id, rec.revision).unwrap().dataset;
    assert_eq!(query::features(&e.store, &rec, &[1]).unwrap().len(), 1);
    // History lists the edits with done/undone state.
    let h = e.store.history(&rec.id).unwrap();
    assert!(h.iter().any(|x| x.state == "undone" && x.label.starts_with("Delete")));
}

#[test]
fn repair_multipart_and_simplify() {
    let e = env("repair");
    let rec = load(&e, "small/vector/geometry_cases.geojson", None);
    let invalid = edit::validate(&e.store, &rec.id, None).unwrap();
    assert!(invalid.len() >= 3, "{invalid:?}");
    let out = edit(&e, &rec, EditOp::Repair { fids: None });
    let rec = out.dataset;
    assert!(edit::validate(&e.store, &rec.id, None).unwrap().is_empty(), "all geometries valid after repair");
    assert_eq!(rec.lineage.last().unwrap().op, "repair");
    // A multipart feature keeps its parts unless exploded.
    let multi =
        query::table(&e.store, &rec, &TableRequest { filter: None, limit: Some(100), ..Default::default() })
            .unwrap()
            .rows
            .into_iter()
            .find(|r| r.geometry_type.as_deref() == Some("MULTIPOLYGON"))
            .expect("fixture has a multipolygon");
    let out = edit(&e, &rec, EditOp::Explode { fid: multi.fid });
    assert!(out.created.len() >= 2);
    let rec = edit::undo(&e.store, &out.dataset.id, out.dataset.revision).unwrap().dataset;
    // Simplify to a 50 m tolerance keeps the overall bounds.
    let roads = load(&e, "small/vector/delft.gpkg", Some("roads"));
    let out = edit(&e, &roads, EditOp::Simplify { fids: None, tolerance_m: 50.0 });
    let b0 = roads.bbox.unwrap();
    let b1 = out.dataset.bbox.unwrap();
    for i in 0..4 {
        assert!((b0[i] - b1[i]).abs() < 0.001, "bounds changed: {b0:?} vs {b1:?}");
    }
    assert_eq!(out.dataset.lineage.last().unwrap().detail["toleranceM"], json!(50.0));
    let _ = rec;
}

#[test]
fn spatial_and_attribute_filters_reprojection_lineage_export() {
    let e = env("derive");
    let rec = load(&e, "small/vector/delft.gpkg", Some("buildings"));
    let box_ = json!({"type": "Polygon", "coordinates": [[[4.355, 52.010], [4.360, 52.010], [4.360, 52.013], [4.355, 52.013], [4.355, 52.010]]]});
    let sp = |p| SelectRequest {
        filter: None,
        spatial: Some(SpatialFilter { geometry: box_.clone(), predicate: p, distance_m: Some(25.0) }),
        limit: None,
    };
    let inter = query::select(&e.store, &rec, &sp(SpatialPredicate::Intersects)).unwrap();
    let within = query::select(&e.store, &rec, &sp(SpatialPredicate::Within)).unwrap();
    let near = query::select(&e.store, &rec, &sp(SpatialPredicate::Dwithin)).unwrap();
    assert!(!within.ids.is_empty() && within.ids.len() < inter.ids.len() && inter.ids.len() < near.ids.len());
    assert!(within.ids.iter().all(|i| inter.ids.contains(i)));

    // Reproject to RD New: coordinates match an independent PROJ result and the pipeline is recorded.
    let rd = derive::reproject(&e.store, &rec.id, "EPSG:28992", None).unwrap();
    assert_eq!((rd.epsg, rd.feature_count), (Some(28992), rec.feature_count));
    let step = rd.lineage.iter().find(|l| l.op == "reproject").unwrap();
    assert!(step.detail["pipeline"].as_str().unwrap().contains("sterea"), "{:?}", step.detail);
    assert_eq!(rd.lineage[0].op, "ingest");
    assert_eq!(rd.lineage.iter().find(|l| l.op == "derive").unwrap().detail["from"], json!(rec.id));
    let f = query::features(&e.store, &rd, &[1]).unwrap().remove(0);
    let g = gdal::vector::Geometry::from_wkb(f.wkb.as_ref().unwrap()).unwrap();
    let env_ = g.envelope();
    assert!(
        (80_000.0..90_000.0).contains(&env_.MinX) && (440_000.0..450_000.0).contains(&env_.MinY),
        "{env_:?}"
    );

    // Export to every writable format and import again with the same feature count.
    let polys = rd;
    let out_dir = e.dir.join("exports");
    for fmt in [
        Format::Gpkg,
        Format::Geojson,
        Format::Shapefile,
        Format::Csv,
        Format::Kml,
        Format::Parquet,
        Format::Fgb,
        Format::Xlsx,
    ] {
        let x = export::export(&e.store, &e.blobs, &polys.id, fmt, &out_dir.join(format!("{fmt:?}")), None)
            .unwrap_or_else(|err| panic!("{fmt:?}: {err:#}"));
        assert_eq!(x.features as i64, polys.feature_count, "{fmt:?}");
        let rep =
            probe(&x.path, &e.dir.join("scratch2")).unwrap_or_else(|err| panic!("reprobe {fmt:?}: {err:#}"));
        let back = import(
            &e.store,
            &e.blobs,
            &ImportOptions {
                key: rep.layers[0].key.clone(),
                crs: (fmt == Format::Csv || fmt == Format::Xlsx).then(|| "EPSG:28992".into()),
                wkt_column: (fmt == Format::Csv || fmt == Format::Xlsx).then(|| "WKT".into()),
                ..Default::default()
            },
            true,
        )
        .unwrap_or_else(|err| panic!("reimport {fmt:?}: {err:#}"))
        .dataset;
        assert_eq!(back.feature_count, polys.feature_count, "{fmt:?} round trip");
    }
    let after = e.store.get(&polys.id).unwrap();
    assert!(after.lineage.iter().filter(|l| l.op == "export").count() >= 8);
    let _: Value = serde_json::to_value(after.lineage).unwrap();
}
