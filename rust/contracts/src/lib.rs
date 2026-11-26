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

fn schema_json(name: &str) -> serde_json::Value {
    let src =
        SCHEMA_SOURCES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("unknown schema {name}")).1;
    serde_json::from_str(src).expect("checked-in schema is valid JSON")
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
        map.entry(schema.to_string())
            .or_insert_with(|| {
                let mut retriever = std::collections::HashMap::new();
                for (name, _) in SCHEMA_SOURCES {
                    retriever.insert(format!("https://schemas.solvor.dev/v1/{name}"), schema_json(name));
                }
                std::sync::Arc::new(
                    jsonschema::options()
                        .with_retriever(MapRetriever(retriever))
                        .build(&schema_json(schema))
                        .expect("schema compiles"),
                )
            })
            .clone()
    };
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
