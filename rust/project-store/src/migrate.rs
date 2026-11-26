//! Project document migrations. Shared by the desktop store and the hosted API so a
//! document rolls forward identically everywhere.

use serde_json::{Map, Value, json};

use solvor_contracts::PROJECT_SCHEMA_VERSION;

#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error("document has no integer schemaVersion")]
    NoVersion,
    #[error("document schemaVersion {0} is newer than this build supports ({PROJECT_SCHEMA_VERSION})")]
    TooNew(i64),
    #[error("migrated document is invalid: {0}")]
    Invalid(String),
}

/// Roll a document forward to the current schema version. Returns the migrated document and
/// the list of versions it passed through (empty when already current).
pub fn migrate_document(mut doc: Value) -> Result<(Value, Vec<i64>), MigrateError> {
    let mut applied = Vec::new();
    loop {
        let v = doc.get("schemaVersion").and_then(Value::as_i64).ok_or(MigrateError::NoVersion)?;
        if v == PROJECT_SCHEMA_VERSION {
            break;
        }
        if v > PROJECT_SCHEMA_VERSION {
            return Err(MigrateError::TooNew(v));
        }
        doc = match v {
            1 => v1_to_v2(doc),
            2 => v2_to_v3(doc),
            3 => v3_to_v4(doc),
            4 => v4_to_v5(doc),
            other => return Err(MigrateError::Invalid(format!("no migration from version {other}"))),
        };
        applied.push(v);
    }
    let errors = solvor_contracts::validate("project.schema.json", &doc);
    if !errors.is_empty() {
        return Err(MigrateError::Invalid(errors.join("; ")));
    }
    Ok((doc, applied))
}

/// v5 added basemap settings (provider per kind, online or device data, custom basemaps and
/// offline areas) and "custom:<id>" basemaps; all optional, so a v4 document only needs the bump.
fn v4_to_v5(mut doc: Value) -> Value {
    doc["schemaVersion"] = json!(5);
    doc
}

/// v4 (Phase 7) added layer renderers and labels, the split view, print layouts, charts and
/// dashboards; all optional, so every v3 document is a valid v4 document once bumped.
fn v3_to_v4(mut doc: Value) -> Value {
    doc["schemaVersion"] = json!(4);
    doc
}

/// v3 added user-dataset and live-service layer sources and saved layer filters; every v2
/// document is a valid v3 document once its version is bumped.
fn v2_to_v3(mut doc: Value) -> Value {
    doc["schemaVersion"] = json!(3);
    doc
}

/// v1 had a flat `layers` list with an optional `group` name, no basemap and no bookmarks.
fn v1_to_v2(v1: Value) -> Value {
    let mut out = Map::new();
    for key in ["id", "name", "createdAt"] {
        if let Some(v) = v1.get(key) {
            out.insert(key.into(), v.clone());
        }
    }
    out.insert("schemaVersion".into(), json!(2));
    out.insert("basemap".into(), json!("street"));
    if let Some(cp) = v1.get("coordinatePreferences").and_then(Value::as_object) {
        let mut prefs = Map::new();
        if let Some(d) = cp.get("display").and_then(Value::as_str) {
            // v2 supports decimal degrees and DMS; other v1 displays fall back to degrees.
            prefs.insert("display".into(), json!(if d == "dms" { "dms" } else { "decimal_degrees" }));
        }
        if let Some(u) = cp.get("distanceUnits").and_then(Value::as_str) {
            prefs.insert("distanceUnits".into(), json!(if u == "imperial" { "imperial" } else { "metric" }));
        }
        out.insert("coordinatePreferences".into(), Value::Object(prefs));
    }
    let views: Vec<Value> = v1
        .get("views")
        .and_then(Value::as_array)
        .map(|vs| {
            vs.iter()
                .map(|v| {
                    let mut o = Map::new();
                    for k in ["id", "center", "zoom", "bearing", "pitch"] {
                        if let Some(x) = v.get(k) {
                            o.insert(k.into(), x.clone());
                        }
                    }
                    Value::Object(o)
                })
                .collect()
        })
        .unwrap_or_default();
    out.insert("views".into(), Value::Array(views));

    // Group layers by their v1 group name, preserving first-seen order.
    let mut tree: Vec<Value> = Vec::new();
    let mut group_index: Vec<(String, usize)> = Vec::new();
    for layer in v1.get("layers").and_then(Value::as_array).cloned().unwrap_or_default() {
        let node = json!({
            "kind": "layer",
            "id": layer["id"],
            "name": layer["name"],
            "source": layer["source"],
            "visible": layer["visible"],
            "opacity": layer["opacity"],
        });
        match layer.get("group").and_then(Value::as_str) {
            Some(g) => {
                if let Some((_, idx)) = group_index.iter().find(|(n, _)| n == g) {
                    tree[*idx]["children"].as_array_mut().unwrap().push(node);
                } else {
                    group_index.push((g.to_string(), tree.len()));
                    tree.push(json!({
                        "kind": "group",
                        "id": format!("group-{}", tree.len() + 1),
                        "name": g,
                        "visible": true,
                        "expanded": true,
                        "children": [node],
                    }));
                }
            }
            None => tree.push(node),
        }
    }
    out.insert("layerTree".into(), Value::Array(tree));
    out.insert("bookmarks".into(), json!([]));
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(name: &str) -> Value {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/contracts/examples")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn v1_example_rolls_forward_to_the_current_version() {
        let (doc, applied) = migrate_document(example("project-v1.minimal.json")).unwrap();
        assert_eq!(applied, vec![1, 2, 3, 4]);
        assert_eq!(doc["schemaVersion"], 5);
        assert_eq!(doc["layerTree"][0]["kind"], "group");
        assert_eq!(doc["layerTree"][0]["name"], "Basemap");
        assert_eq!(doc["layerTree"][0]["children"][0]["id"], "osm-roads");
        assert_eq!(doc["basemap"], "street");
    }

    #[test]
    fn v2_example_rolls_forward_to_v4_unchanged() {
        let v2 = example("project-v2.example.json");
        let (doc, applied) = migrate_document(v2.clone()).unwrap();
        assert_eq!(applied, vec![2, 3, 4]);
        assert_eq!(doc["schemaVersion"], 5);
        assert_eq!(doc["layerTree"], v2["layerTree"]);
    }

    #[test]
    fn v3_example_rolls_forward_to_v4_unchanged() {
        let v3 = example("project-v3.example.json");
        let (doc, applied) = migrate_document(v3.clone()).unwrap();
        assert_eq!(applied, vec![3, 4]);
        assert_eq!(doc["schemaVersion"], 5);
        assert_eq!(doc["layerTree"], v3["layerTree"]);
        assert!(doc.get("layouts").is_none());
    }

    #[test]
    fn v4_example_rolls_forward_to_v5_without_basemap_settings() {
        let v4 = example("project-v4.example.json");
        let (doc, applied) = migrate_document(v4.clone()).unwrap();
        assert_eq!(applied, vec![4]);
        assert_eq!(doc["schemaVersion"], 5);
        assert_eq!(doc["basemap"], v4["basemap"]);
        assert!(doc.get("basemaps").is_none());
    }

    #[test]
    fn current_documents_pass_through_and_newer_are_refused() {
        let (doc, applied) = migrate_document(example("project.example.json")).unwrap();
        assert!(applied.is_empty());
        assert_eq!(doc, example("project.example.json"));
        let mut newer = example("project.example.json");
        newer["schemaVersion"] = json!(99);
        assert!(matches!(migrate_document(newer), Err(MigrateError::TooNew(99))));
    }
}
