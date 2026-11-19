//! Generate Rust types from the checked-in JSON Schemas in packages/contracts/schemas.
//!
//! External `common.schema.json#/definitions/X` references are inlined into each
//! schema's own `definitions` so typify can resolve them.

use std::{env, fs, path::PathBuf};

use serde_json::Value;

const SCHEMAS: &[(&str, &str)] = &[
    ("project.schema.json", "project"),
    ("dataset-revision.schema.json", "dataset_revision"),
    ("error.schema.json", "error"),
    ("fixture-manifest.schema.json", "fixture_manifest"),
];

fn rewrite_refs(v: &mut Value) {
    match v {
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get_mut("$ref")
                && let Some(rest) = r.strip_prefix("common.schema.json")
            {
                *r = rest.to_string();
            }
            for (_, child) in map.iter_mut() {
                rewrite_refs(child);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(rewrite_refs),
        _ => {}
    }
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let schema_dir = manifest.join("../../packages/contracts/schemas");
    println!("cargo:rerun-if-changed={}", schema_dir.display());
    let common: Value =
        serde_json::from_str(&fs::read_to_string(schema_dir.join("common.schema.json")).unwrap()).unwrap();
    let common_defs = common["definitions"].as_object().unwrap().clone();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());

    for (file, module) in SCHEMAS {
        let mut schema: Value =
            serde_json::from_str(&fs::read_to_string(schema_dir.join(file)).unwrap()).unwrap();
        rewrite_refs(&mut schema);
        let obj = schema.as_object_mut().unwrap();
        obj.remove("$id");
        let defs = obj
            .entry("definitions")
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .unwrap();
        for (k, v) in &common_defs {
            defs.entry(k.clone()).or_insert_with(|| v.clone());
        }
        let root: schemars::schema::RootSchema = serde_json::from_value(schema).unwrap();
        let mut space = typify::TypeSpace::new(&typify::TypeSpaceSettings::default());
        space.add_root_schema(root).unwrap();
        let file_ast = syn::parse2::<syn::File>(space.to_stream().unwrap()).unwrap();
        fs::write(out.join(format!("{module}.rs")), prettyplease::unparse(&file_ast)).unwrap();
    }
}
