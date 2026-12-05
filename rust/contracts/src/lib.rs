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
generated!(project_v1, "project_v1.rs");
generated!(project_v2, "project_v2.rs");
generated!(project_v3, "project_v3.rs");
generated!(project_v4, "project_v4.rs");
generated!(dataset_revision, "dataset_revision.rs");
generated!(error, "error.rs");
generated!(fixture_manifest, "fixture_manifest.rs");
generated!(catalog, "catalog.rs");
generated!(feature_query, "feature_query.rs");
generated!(publication, "publication.rs");

/// Current project document schema version; older documents are migrated by the store.
pub const PROJECT_SCHEMA_VERSION: i64 = 5;
/// Highest public map viewer contract this build serves.
pub const VIEWER_VERSION: i64 = 1;

macro_rules! schema_sources {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!("../../../packages/contracts/schemas/", $name)))),*]
    };
}

pub const SCHEMA_SOURCES: &[(&str, &str)] = schema_sources![
    "common.schema.json",
    "project.schema.json",
    "project-v1.schema.json",
    "project-v2.schema.json",
    "project-v3.schema.json",
    "project-v4.schema.json",
    "dataset-revision.schema.json",
    "error.schema.json",
    "fixture-manifest.schema.json",
    "catalog.schema.json",
    "feature-query.schema.json",
    "publication.schema.json",
];

fn schema_source(name: &str) -> Option<&'static str> {
    SCHEMA_SOURCES.iter().find_map(|&(key, source)| (key == name).then_some(source))
}

/// Validate `value` against the named schema (for example `project.schema.json`).
/// Returns human-readable errors; empty when valid. Compiled validators are cached.
pub fn validate(schema: &str, value: &serde_json::Value) -> Vec<String> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, std::sync::Arc<jsonschema::Validator>>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let validator = {
        let mut map = cache.lock().unwrap();
        if let Some(validator) = map.get(schema) {
            validator.clone()
        } else {
            let source = schema_source(schema).unwrap_or_else(|| panic!("unknown schema {schema}"));
            let parsed = serde_json::from_str(source).expect("checked-in schema is valid JSON");
            let validator = std::sync::Arc::new(
                jsonschema::options()
                    .with_retriever(BundledRetriever)
                    .build(&parsed)
                    .expect("schema compiles"),
            );
            map.insert(schema.to_owned(), validator.clone());
            validator
        }
    };
    validator.iter_errors(value).map(|e| format!("{} {}", e.instance_path(), e)).collect()
}

struct BundledRetriever;

impl jsonschema::Retrieve for BundledRetriever {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        let source = uri
            .as_str()
            .strip_prefix("https://schemas.solvor.dev/v1/")
            .and_then(schema_source)
            .ok_or_else(|| format!("schema {uri} is not bundled"))?;
        Ok(serde_json::from_str(source)?)
    }
}
