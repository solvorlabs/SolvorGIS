//! Turn a built region data set into an installable offline package (`.sgispack`), with a
//! starter project, so the region works with networking disabled after one install.
//!
//!   solvor-pack --dataset <data set dir> --out <file.sgispack> [--name <name>] [--max-zoom 14]
//!
//! Used by pipelines/public-data/pack_region.py after build_dataset.py --pin <region>.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use solvor_gis_engine::dataset::DataSet;
use solvor_workspace_data::{
    blobs::Blobs,
    package::{self, PackageRequest},
};

fn arg(args: &[String], name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).cloned()
}

/// A starter project for the region: its view, and roads, places and boundaries on the map.
fn starter_project(catalog: &Value, name: &str) -> Value {
    let layer = |logical: &str, visible: bool| -> Option<Value> {
        let d = catalog["datasets"].as_array()?.iter().find(|d| d["logicalId"] == logical)?;
        Some(json!({
            "kind": "layer",
            "id": format!("layer-{}", logical.replace('.', "-")),
            "name": d["title"],
            "source": {"datasetLogicalId": logical, "revisionId": d["revisionId"]},
            "visible": visible,
            "opacity": 1,
        }))
    };
    let tree: Vec<Value> = [("osm.places", true), ("osm.roads", true), ("osm.boundaries", false)]
        .into_iter()
        .filter_map(|(l, v)| layer(l, v))
        .collect();
    let region = &catalog["region"];
    json!({
        "id": "project_00000000000000000000000000",
        "schemaVersion": solvor_contracts::PROJECT_SCHEMA_VERSION,
        "name": name,
        "createdAt": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "dataSet": {"id": catalog["id"], "version": catalog["version"]},
        "basemap": "street",
        "coordinatePreferences": {"display": "decimal_degrees", "distanceUnits": "metric"},
        "views": [{"id": "main", "center": region["center"], "zoom": region["zoom"], "bearing": 0, "pitch": 0}],
        "layerTree": tree,
        "bookmarks": [],
    })
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(arg(&args, "--dataset").context("missing --dataset")?);
    let out = PathBuf::from(arg(&args, "--out").context("missing --out")?);
    let max_zoom: u8 = arg(&args, "--max-zoom").map(|v| v.parse()).transpose()?.unwrap_or(14);
    let t0 = std::time::Instant::now();
    let (ds, report) =
        DataSet::open(&dir, true).with_context(|| format!("open data set {}", dir.display()))?;
    if !report.signature_ok {
        bail!("the data set signature does not verify");
    }
    let catalog = ds.catalog.clone();
    let name = arg(&args, "--name")
        .unwrap_or_else(|| catalog["region"]["name"].as_str().unwrap_or("Region").to_string());
    let bbox: Vec<f64> = catalog["region"]["bbox"]
        .as_array()
        .context("catalog has no region bbox")?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    let [w, s, e, n] = bbox.as_slice() else { bail!("catalog region bbox must be [w, s, e, n]") };
    let work = out.with_extension("work");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let blobs = Blobs::new(&work);
    let req = PackageRequest {
        name: name.clone(),
        bbox: [*w, *s, *e, *n],
        min_zoom: 0,
        max_zoom,
        project: starter_project(&catalog, &name),
        user_layers: vec![],
        include_imagery: true,
        include_search: true,
        include_routing: true,
        include_population: true,
        basemap: None,
    };
    let m = package::build(&ds, None, None, &blobs, &req)?;
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = package::write_container(&m, &blobs, &out)?;
    let _ = std::fs::remove_dir_all(&work);
    println!(
        "{}",
        json!({
            "package": out, "bytes": bytes, "name": m.name, "id": m.id,
            "dataSet": {"id": catalog["id"], "version": catalog["version"]},
            "entries": m.entries.len(), "seconds": t0.elapsed().as_secs_f64(),
        })
    );
    Ok(())
}
