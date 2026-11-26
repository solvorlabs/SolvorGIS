//! Generate Rust types from the checked-in JSON Schemas in packages/contracts/schemas.
//!
//! typify resolves only local references, so each schema is bundled first: every
//! external reference (`other.schema.json#/definitions/X` or a whole `other.schema.json`)
//! is copied into the root's `definitions` together with everything it references.

use std::{collections::BTreeMap, env, fs, path::Path, path::PathBuf};

use serde_json::{Map, Value};

const SCHEMAS: &[(&str, &str)] = &[
    ("project.schema.json", "project"),
    ("project-v1.schema.json", "project_v1"),
    ("project-v2.schema.json", "project_v2"),
    ("project-v3.schema.json", "project_v3"),
    ("project-v4.schema.json", "project_v4"),
    ("dataset-revision.schema.json", "dataset_revision"),
    ("error.schema.json", "error"),
    ("fixture-manifest.schema.json", "fixture_manifest"),
    ("catalog.schema.json", "catalog"),
    ("feature-query.schema.json", "feature_query"),
    ("publication.schema.json", "publication"),
];

fn load(dir: &Path, file: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}")))
        .unwrap_or_else(|e| panic!("{file}: {e}"))
}

struct Bundler<'a> {
    dir: &'a Path,
    defs: BTreeMap<String, Value>,
}

impl Bundler<'_> {
    /// Rewrite refs inside `v`, which belongs to schema file `file`.
    fn rewrite(&mut self, v: &mut Value, file: &str) {
        match v {
            Value::Object(map) => {
                if let Some(Value::String(r)) = map.get("$ref").cloned() {
                    let (target_file, pointer) = match r.split_once('#') {
                        Some((f, p)) => {
                            (if f.is_empty() { file.to_string() } else { f.to_string() }, p.to_string())
                        }
                        None => (r.clone(), String::new()),
                    };
                    let name = self.import(&target_file, &pointer);
                    map.insert("$ref".into(), Value::String(format!("#/definitions/{name}")));
                }
                for (k, child) in map.iter_mut() {
                    if k != "$ref" {
                        self.rewrite(child, file);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|c| self.rewrite(c, file)),
            _ => {}
        }
    }

    /// Ensure the referenced definition (or whole schema) exists in `defs`; return its name.
    fn import(&mut self, file: &str, pointer: &str) -> String {
        let schema = load(self.dir, file);
        let (name, mut body) = if pointer.is_empty() {
            let title = schema["title"].as_str().expect("referenced schema needs a title").to_string();
            let mut root = schema.as_object().unwrap().clone();
            for k in ["$schema", "$id", "definitions"] {
                root.remove(k);
            }
            (title, Value::Object(root))
        } else {
            let name = pointer.rsplit('/').next().unwrap().to_string();
            (name, schema.pointer(pointer).unwrap_or_else(|| panic!("{file}#{pointer} not found")).clone())
        };
        if let Some(existing) = self.defs.get(&name) {
            if existing.is_null() {
                return name; // being imported (recursive reference)
            }
            return name;
        }
        self.defs.insert(name.clone(), Value::Null);
        self.rewrite(&mut body, file);
        self.defs.insert(name.clone(), body);
        name
    }
}

fn bundle(dir: &Path, file: &str) -> Value {
    let mut schema = load(dir, file);
    let mut b = Bundler { dir, defs: BTreeMap::new() };
    // Local definitions first so their names are stable.
    if let Some(Value::Object(defs)) = schema.get("definitions").cloned() {
        for (k, mut v) in defs {
            if !b.defs.contains_key(&k) {
                b.defs.insert(k.clone(), Value::Null);
                b.rewrite(&mut v, file);
                b.defs.insert(k, v);
            }
        }
    }
    let obj = schema.as_object_mut().unwrap();
    obj.remove("$id");
    obj.remove("definitions");
    let mut root = Value::Object(obj.clone());
    b.rewrite(&mut root, file);
    let mut defs = Map::new();
    for (k, v) in b.defs {
        defs.insert(k, v);
    }
    root.as_object_mut().unwrap().insert("definitions".into(), Value::Object(defs));
    root
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let schema_dir = manifest.join("../../packages/contracts/schemas");
    println!("cargo:rerun-if-changed={}", schema_dir.display());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    for (file, module) in SCHEMAS {
        let bundled = bundle(&schema_dir, file);
        let root: schemars::schema::RootSchema = serde_json::from_value(bundled).unwrap();
        let mut space = typify::TypeSpace::new(&typify::TypeSpaceSettings::default());
        space.add_root_schema(root).unwrap_or_else(|e| panic!("{file}: {e}"));
        let file_ast = syn::parse2::<syn::File>(space.to_stream().unwrap()).unwrap();
        fs::write(out.join(format!("{module}.rs")), prettyplease::unparse(&file_ast)).unwrap();
    }
}
