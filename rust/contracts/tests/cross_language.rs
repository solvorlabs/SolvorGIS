//! Cross-language decoding: the same example documents that the TypeScript tests
//! validate must decode into the generated Rust types, re-encode losslessly and
//! validate against the canonical schema.

use std::{fs, path::PathBuf};

use serde_json::Value;
use solvor_contracts::{dataset_revision, error, fixture_manifest, project, validate};

fn examples() -> Vec<(String, Value)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packages/contracts/examples");
    let mut out: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            (name, serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap())
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Normalize JSON numbers to f64 so `0` and `0.0` compare equal (schema `number` fields
/// decode to f64 and re-encode with a fractional part).
fn normalize(v: &Value) -> Value {
    match v {
        Value::Number(n) => serde_json::json!(n.as_f64().unwrap_or(f64::NAN)),
        Value::Array(a) => Value::Array(a.iter().map(normalize).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), normalize(v))).collect()),
        other => other.clone(),
    }
}

fn roundtrip<T: serde::de::DeserializeOwned + serde::Serialize>(v: &Value) -> Result<Value, String> {
    let typed: T = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    serde_json::to_value(&typed).map_err(|e| e.to_string())
}

#[test]
fn examples_decode_and_validate() {
    let mut checked = 0;
    for (name, value) in examples() {
        let prefix = name.split('.').next().unwrap();
        let invalid = name.contains(".invalid.");
        let (schema, decoded) = match prefix {
            "project" => ("project.schema.json", roundtrip::<project::ProjectDocument>(&value)),
            "dataset-revision" => {
                ("dataset-revision.schema.json", roundtrip::<dataset_revision::DatasetRevision>(&value))
            }
            "error" => ("error.schema.json", roundtrip::<error::SolvorError>(&value)),
            "fixture-manifest" => {
                ("fixture-manifest.schema.json", roundtrip::<fixture_manifest::FixtureManifest>(&value))
            }
            _ => continue,
        };
        let errors = validate(schema, &value);
        if invalid {
            // The canonical gate is schema validation (Ajv in TypeScript, `jsonschema` here).
            // Generated types are structural: typify does not enforce every keyword
            // (e.g. `minProperties`), so a type may still decode an invalid document.
            assert!(!errors.is_empty(), "{name} should be rejected by the schema");
            let _ = decoded;
        } else {
            assert!(errors.is_empty(), "{name}: {errors:?}");
            assert_eq!(normalize(&decoded.unwrap()), normalize(&value), "{name} must round-trip losslessly");
        }
        checked += 1;
    }
    assert!(checked >= 7);
}

#[test]
fn checked_in_fixture_manifest_decodes() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/manifest.json");
    let value: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(validate("fixture-manifest.schema.json", &value), Vec::<String>::new());
    let _: fixture_manifest::FixtureManifest = serde_json::from_value(value).unwrap();
}
