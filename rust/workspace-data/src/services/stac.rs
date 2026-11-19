//! STAC API item search (bounds/date), stored as a footprint layer so the same query can run
//! against packaged records offline.

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Fetch, SourceDef, create_snapshot, parse_geojson_features};
use crate::{
    model::{DatasetRecord, LineageStep},
    net::{self, NetPolicy, Validators},
    query::{SelectRequest, SpatialFilter, SpatialPredicate},
    store::FeatureStore,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StacQuery {
    pub bbox: Option<[f64; 4]>,
    /// RFC 3339 instant or interval "start/end" ("../end" and "start/.." allowed).
    pub datetime: Option<String>,
    #[serde(default)]
    pub collections: Vec<String>,
    pub max_items: Option<usize>,
}

fn api_root(url: &str) -> String {
    let u = url.split('?').next().unwrap_or(url).trim_end_matches('/');
    u.strip_suffix("/search").unwrap_or(u).to_string()
}

pub fn search(url: &str, q: &StacQuery, p: &NetPolicy) -> Result<(Vec<Value>, usize)> {
    let max = q.max_items.unwrap_or(500).clamp(1, 10_000);
    let mut body = json!({"limit": max.min(100)});
    if let Some(b) = q.bbox {
        body["bbox"] = json!(b);
    }
    if let Some(d) = &q.datetime {
        body["datetime"] = json!(d);
    }
    if !q.collections.is_empty() {
        body["collections"] = json!(q.collections);
    }
    let mut endpoint = format!("{}/search", api_root(url));
    let mut items = Vec::new();
    let mut pages = 0;
    let mut method_get: Option<String> = None;
    loop {
        let v = match &method_get {
            Some(href) => net::get_json(href, p)?.0,
            None => net::post_json(&endpoint, &body, p)
                .map_err(|e| anyhow!("{e:#} (is this a STAC API with item search?)"))?,
        };
        if v["type"] != "FeatureCollection" {
            bail!("the STAC search did not return an ItemCollection");
        }
        items.extend(v["features"].as_array().cloned().unwrap_or_default());
        pages += 1;
        if items.len() >= max || pages > 100 {
            items.truncate(max);
            break;
        }
        let next = v["links"].as_array().and_then(|l| l.iter().find(|x| x["rel"] == "next")).cloned();
        match next {
            Some(n) => {
                let href = n["href"].as_str().unwrap_or("").to_string();
                if n["method"].as_str().unwrap_or("GET").eq_ignore_ascii_case("POST") {
                    if let Some(b) = n["body"].as_object() {
                        for (k, val) in b {
                            body[k] = val.clone();
                        }
                    }
                    if !href.is_empty() {
                        endpoint = href;
                    }
                    method_get = None;
                } else {
                    method_get = Some(href);
                }
            }
            None => break,
        }
    }
    Ok((items, pages))
}

/// Item → footprint feature with the properties the offline query uses.
fn footprint(item: &Value) -> Value {
    let props = &item["properties"];
    let assets: serde_json::Map<String, Value> = item["assets"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, a)| (k.clone(), json!({"href": a["href"], "type": a["type"], "title": a["title"]})))
                .collect()
        })
        .unwrap_or_default();
    json!({
        "type": "Feature",
        "id": item["id"],
        "geometry": item["geometry"],
        "properties": {
            "item_id": item["id"],
            "collection": item["collection"],
            "datetime": props["datetime"],
            "cloud_cover": props["eo:cloud_cover"],
            "platform": props["platform"],
            "assets": Value::Object(assets).to_string(),
            "self": item["links"].as_array().and_then(|l| l.iter().find(|x| x["rel"] == "self")).and_then(|x| x["href"].as_str()).unwrap_or(""),
        }
    })
}

pub fn fetch(src: &SourceDef, p: &NetPolicy) -> Result<Fetch> {
    let q: StacQuery = serde_json::from_value(Value::Object(src.params.clone())).unwrap_or_default();
    let (items, pages) = search(&src.url, &q, p)?;
    let feats: Vec<Value> = items.iter().map(footprint).collect();
    let parsed = parse_geojson_features(&feats, false)?;
    let detail = json!({"service": "STAC API", "url": api_root(&src.url), "query": q, "items": items.len(), "pages": pages});
    Ok(Fetch::Data { parsed, validators: Validators::default(), detail })
}

pub fn snapshot(
    store: &dyn FeatureStore,
    url: &str,
    q: StacQuery,
    name: Option<String>,
    p: &NetPolicy,
) -> Result<DatasetRecord> {
    let params = serde_json::to_value(&q)?.as_object().cloned().unwrap_or_default();
    let src = SourceDef {
        kind: "stac".into(),
        url: api_root(url),
        params,
        refresh: Default::default(),
        read_only: true,
    };
    match fetch(&src, p)? {
        Fetch::Data { parsed, detail, .. } => create_snapshot(
            store,
            &name.unwrap_or_else(|| "STAC search".into()),
            parsed,
            src,
            LineageStep::new("snapshot", detail),
        ),
        Fetch::NotModified => Err(anyhow!("unexpected not-modified")),
    }
}

/// The same bounds/date query, as a selection over a stored footprint layer (works offline).
pub fn packaged_query(bbox: Option<[f64; 4]>, datetime: Option<&str>) -> Result<SelectRequest> {
    let filter = match datetime {
        None => None,
        Some(d) => {
            let clean = |s: &str| s.replace('\'', "");
            let (a, b) = d.split_once('/').map(|(a, b)| (a.trim(), b.trim())).unwrap_or((d.trim(), d.trim()));
            let mut parts = Vec::new();
            if a != ".." && !a.is_empty() {
                parts.push(format!("datetime >= '{}'", clean(a)));
            }
            if b != ".." && !b.is_empty() {
                parts.push(format!("datetime <= '{}'", clean(b)));
            }
            (!parts.is_empty()).then(|| parts.join(" AND "))
        }
    };
    let spatial = bbox.map(|b| SpatialFilter {
        geometry: json!({"type": "Polygon", "coordinates": [[[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]], [b[0], b[1]]]]}),
        predicate: SpatialPredicate::Intersects,
        distance_m: None,
    });
    Ok(SelectRequest { filter, spatial, limit: Some(10_000) })
}
