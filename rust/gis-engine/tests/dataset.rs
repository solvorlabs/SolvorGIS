//! Integration checks against the built public data set (skipped when it is not built:
//! run `pixi run python pipelines/public-data/build_dataset.py`).

use std::path::PathBuf;

use serde_json::json;
use solvor_gis_engine::{
    dataset::{DataSet, Resolved, dev_dataset_root},
    elevation,
    query::{self, FeatureQuery, Predicate},
};

fn root() -> Option<PathBuf> {
    dev_dataset_root(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."), "solvor-delft")
}

#[test]
fn signed_dataset_verifies_and_answers_queries() {
    let Some(root) = root() else {
        eprintln!("data set not built; skipping");
        return;
    };
    let (ds, report) = DataSet::open(&root, true).expect("data set verifies");
    assert!(report.signature_ok && report.files_checked > 10);
    assert!(ds.file("../catalog.json").is_none() && ds.file("not-listed.bin").is_none());

    let Resolved::Features { gpkg, layer } = ds.resolve("osm.buildings").unwrap() else { panic!() };
    // Delft Markt (market square) area.
    let poly = json!({"type": "Polygon", "coordinates": [[[4.3585, 52.0110], [4.3605, 52.0110], [4.3605, 52.0125], [4.3585, 52.0125], [4.3585, 52.0110]]]});
    let inter = query::query(
        &gpkg,
        &layer,
        &FeatureQuery {
            dataset_logical_id: "osm.buildings".into(),
            geometry: poly.clone(),
            predicate: Predicate::Intersects,
            distance_m: None,
            limit: None,
        },
    )
    .unwrap();
    let within = query::query(
        &gpkg,
        &layer,
        &FeatureQuery {
            dataset_logical_id: "osm.buildings".into(),
            geometry: poly,
            predicate: Predicate::Within,
            distance_m: None,
            limit: None,
        },
    )
    .unwrap();
    assert!(!inter.ids.is_empty());
    assert!(within.ids.len() <= inter.ids.len());
    assert!(within.ids.iter().all(|id| inter.ids.contains(id)));
    // Feature IDs encode OSM ways (…2) or relations (…3).
    assert!(inter.ids.iter().all(|id| id % 10 == 2 || id % 10 == 3));
    let recs = query::features(&gpkg, &layer, &inter.ids[..inter.ids.len().min(5)]).unwrap();
    assert_eq!(recs.len(), inter.ids.len().min(5));

    let dem = ds.elevation_raster().expect("elevation dataset");
    let s = elevation::sample(&dem, &[[4.3571, 52.0116], [10.0, 10.0]]).unwrap();
    assert!(s[0].elevation_m.is_some_and(|z| (-15.0..40.0).contains(&z)));
    assert!(s[1].elevation_m.is_none());
}

#[test]
fn tampered_catalog_is_rejected() {
    let Some(root) = root() else { return };
    let dir = std::env::temp_dir().join(format!("solvor-tamper-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cat: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("catalog.json")).unwrap()).unwrap();
    cat["region"]["name"] = json!("Elsewhere");
    std::fs::write(dir.join("catalog.json"), cat.to_string()).unwrap();
    let err = DataSet::open(&dir, false).unwrap_err().to_string();
    assert!(err.contains("INVALID"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}
