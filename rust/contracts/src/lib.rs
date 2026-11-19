//! Solvor shared contracts for Rust.
//!
//! Types are generated at build time from `packages/contracts/schemas`, the same
//! schemas that generate the TypeScript client types, so both languages decode the
//! same documents. `validate` checks a JSON value against the canonical schema.

#![allow(clippy::all, missing_docs)]

macro_rules! generated {
    ($name:ident, $file:literal) => {
        pub mod $name {
            #![allow(clippy::all, unused_imports, irrefutable_let_patterns, dead_code)]
            include!(concat!(env!("OUT_DIR"), "/", $file));
        }
    };
}

generated!(project, "project.rs");
generated!(dataset_revision, "dataset_revision.rs");
generated!(error, "error.rs");
generated!(fixture_manifest, "fixture_manifest.rs");

pub const SCHEMA_SOURCES: &[(&str, &str)] = &[
    ("common.schema.json", include_str!("../../../packages/contracts/schemas/common.schema.json")),
    ("project.schema.json", include_str!("../../../packages/contracts/schemas/project.schema.json")),
    (
        "dataset-revision.schema.json",
        include_str!("../../../packages/contracts/schemas/dataset-revision.schema.json"),
    ),
    ("error.schema.json", include_str!("../../../packages/contracts/schemas/error.schema.json")),
    (
        "fixture-manifest.schema.json",
        include_str!("../../../packages/contracts/schemas/fixture-manifest.schema.json"),
    ),
];

fn schema_json(name: &str) -> serde_json::Value {
    let src =
        SCHEMA_SOURCES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("unknown schema {name}")).1;
    serde_json::from_str(src).expect("checked-in schema is valid JSON")
}

/// Validate `value` against the named schema (for example `project.schema.json`).
/// Returns human-readable errors; empty when valid.
pub fn validate(schema: &str, value: &serde_json::Value) -> Vec<String> {
    let common = schema_json("common.schema.json");
    let mut retriever = std::collections::HashMap::new();
    retriever.insert("https://schemas.solvor.dev/v1/common.schema.json".to_string(), common);
    let validator = jsonschema::options()
        .with_retriever(MapRetriever(retriever))
        .build(&schema_json(schema))
        .expect("schema compiles");
    validator.iter_errors(value).map(|e| format!("{} {}", e.instance_path(), e)).collect()
}

struct MapRetriever(std::collections::HashMap<String, serde_json::Value>);

impl jsonschema::Retrieve for MapRetriever {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        self.0.get(uri.as_str()).cloned().ok_or_else(|| format!("schema {uri} is not bundled").into())
    }
}
