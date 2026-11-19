//! Scoped REST adapter: a JSON URL mapped to a point/geometry layer, refreshed conditionally.

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Fetch, SourceDef, create_snapshot, parse_geojson_features};
use crate::{
    model::{DatasetRecord, LineageStep},
    net::{self, Conditional, NetPolicy},
    probe::parse_coord,
    store::FeatureStore,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RestMapping {
    /// Dot path to the array of items ("" = the document itself; GeoJSON is detected).
    #[serde(default)]
    pub items_path: String,
    pub id_field: Option<String>,
    pub lon_field: Option<String>,
    pub lat_field: Option<String>,
    /// Field holding a GeoJSON geometry object or WKT text.
    pub geometry_field: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestPreview {
    pub mapping: RestMapping,
    pub keys: Vec<String>,
    pub items: usize,
    pub sample: Vec<Value>,
    pub geojson: bool,
}

fn at_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for p in path.split('.').filter(|s| !s.is_empty()) {
        cur = match cur {
            Value::Object(m) => m.get(p)?,
            Value::Array(a) => a.get(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// Find the first array of objects in a document (breadth-first), returning its dot path.
fn find_items(v: &Value) -> Option<String> {
    let mut queue = vec![(String::new(), v)];
    while let Some((path, node)) = queue.pop() {
        match node {
            Value::Array(a) if a.first().is_some_and(Value::is_object) => return Some(path),
            Value::Object(m) => {
                for (k, x) in m {
                    let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                    queue.insert(0, (p, x));
                }
            }
            _ => {}
        }
    }
    None
}

fn guess(keys: &[String], names: &[&str]) -> Option<String> {
    keys.iter().find(|k| names.contains(&k.to_ascii_lowercase().as_str())).cloned()
}

pub fn preview_doc(doc: &Value) -> Result<RestPreview> {
    if doc["type"] == "FeatureCollection" {
        let feats = doc["features"].as_array().cloned().unwrap_or_default();
        return Ok(RestPreview {
            mapping: RestMapping::default(),
            keys: vec![],
            items: feats.len(),
            sample: feats.into_iter().take(5).collect(),
            geojson: true,
        });
    }
    let path = find_items(doc).ok_or_else(|| anyhow!("the response has no list of records to map"))?;
    let items = at_path(doc, &path).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut keys: Vec<String> = Vec::new();
    for it in items.iter().take(50) {
        if let Some(m) = it.as_object() {
            for k in m.keys() {
                if !keys.contains(k) {
                    keys.push(k.clone());
                }
            }
        }
    }
    let mapping = RestMapping {
        items_path: path,
        id_field: guess(&keys, &["id", "uuid", "code", "station_id", "objectid"]),
        lon_field: guess(&keys, &["lon", "lng", "long", "longitude", "x"]),
        lat_field: guess(&keys, &["lat", "latitude", "y"]),
        geometry_field: guess(&keys, &["geometry", "geom", "location", "wkt"]),
    };
    Ok(RestPreview {
        mapping,
        keys,
        items: items.len(),
        sample: items.into_iter().take(5).collect(),
        geojson: false,
    })
}

pub fn preview(url: &str, p: &NetPolicy) -> Result<RestPreview> {
    let (doc, _) = net::get_json(url, p)?;
    preview_doc(&doc)
}

/// Map a JSON document to GeoJSON features.
pub fn to_features(doc: &Value, m: &RestMapping) -> Result<Vec<Value>> {
    if doc["type"] == "FeatureCollection" {
        return Ok(doc["features"].as_array().cloned().unwrap_or_default());
    }
    let items = at_path(doc, &m.items_path)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("no list of records at '{}'", m.items_path))?;
    let mut out = Vec::with_capacity(items.len());
    for (i, it) in items.iter().enumerate() {
        let Some(obj) = it.as_object() else { continue };
        let geometry = if let Some(gf) = &m.geometry_field {
            match obj.get(gf) {
                Some(g @ Value::Object(_)) => g.clone(),
                Some(Value::String(wkt)) => match gdal::vector::Geometry::from_wkt(wkt) {
                    Ok(g) => serde_json::from_str(&g.json()?)?,
                    Err(_) => Value::Null,
                },
                _ => Value::Null,
            }
        } else {
            match (
                m.lon_field.as_ref().and_then(|f| obj.get(f)).and_then(parse_coord),
                m.lat_field.as_ref().and_then(|f| obj.get(f)).and_then(parse_coord),
            ) {
                (Some(x), Some(y)) => json!({"type": "Point", "coordinates": [x, y]}),
                _ => Value::Null,
            }
        };
        let mut props = Map::new();
        for (k, v) in obj {
            if Some(k) == m.geometry_field.as_ref() {
                continue;
            }
            props.insert(k.clone(), v.clone());
        }
        let id = m.id_field.as_ref().and_then(|f| obj.get(f)).cloned().unwrap_or(json!(i + 1));
        out.push(json!({"type": "Feature", "id": id, "properties": props, "geometry": geometry}));
    }
    Ok(out)
}

pub fn fetch(src: &SourceDef, p: &NetPolicy) -> Result<Fetch> {
    let mapping: RestMapping = serde_json::from_value(Value::Object(src.params.clone())).unwrap_or_default();
    match net::get_conditional(&src.url, &src.refresh.validators, p)? {
        Conditional::NotModified => Ok(Fetch::NotModified),
        Conditional::Fresh(f) => {
            let doc: Value = serde_json::from_slice(&f.bytes)
                .map_err(|_| anyhow!("{} did not return JSON", net::short(&src.url)))?;
            let feats = to_features(&doc, &mapping)?;
            if feats.is_empty() {
                bail!("the response contains no records");
            }
            let parsed = parse_geojson_features(&feats, false)?;
            let detail = json!({"service": "REST", "url": src.url, "records": feats.len(), "etag": f.validators.etag, "lastModified": f.validators.last_modified, "mapping": mapping});
            Ok(Fetch::Data { parsed, validators: f.validators, detail })
        }
    }
}

pub fn snapshot(
    store: &dyn FeatureStore,
    url: &str,
    mapping: RestMapping,
    name: Option<String>,
    p: &NetPolicy,
) -> Result<DatasetRecord> {
    let params = serde_json::to_value(&mapping)?.as_object().cloned().unwrap_or_default();
    let mut src = SourceDef {
        kind: "rest".into(),
        url: url.into(),
        params,
        refresh: Default::default(),
        read_only: true,
    };
    match fetch(&src, p)? {
        Fetch::Data { parsed, validators, detail } => {
            src.refresh.validators = validators;
            create_snapshot(
                store,
                &name.unwrap_or_else(|| net::short(url)),
                parsed,
                src,
                LineageStep::new("snapshot", detail),
            )
        }
        Fetch::NotModified => Err(anyhow!("unexpected not-modified")),
    }
}
