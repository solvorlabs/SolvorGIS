//! OGC API – Features: collections and items paged through `next` links.

use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use serde_json::{Value, json};

use super::{Fetch, SourceDef, create_snapshot, parse_geojson_features, with_params};
use crate::{
    model::{DatasetRecord, Issue, LineageStep},
    net::{self, NetPolicy, Validators},
    store::FeatureStore,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub id: String,
    pub title: String,
    pub bbox: Option<[f64; 4]>,
}

fn base(url: &str) -> String {
    let u = url.split('?').next().unwrap_or(url).trim_end_matches('/');
    u.strip_suffix("/collections").unwrap_or(u).to_string()
}

pub fn collections(url: &str, p: &NetPolicy) -> Result<Vec<Collection>> {
    let b = base(url);
    let (v, _) = net::get_json(&with_params(&format!("{b}/collections"), &[("f", "json".into())])?, p)
        .map_err(|e| anyhow!("{e:#} (is this an OGC API – Features landing page?)"))?;
    let cols =
        v["collections"].as_array().ok_or_else(|| anyhow!("{} lists no collections", net::short(url)))?;
    Ok(cols
        .iter()
        .filter_map(|c| {
            let id = c["id"].as_str()?.to_string();
            let bbox = c["extent"]["spatial"]["bbox"][0].as_array().and_then(|a| {
                Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?, a.get(3)?.as_f64()?])
            });
            Some(Collection { title: c["title"].as_str().unwrap_or(&id).to_string(), id, bbox })
        })
        .collect())
}

fn next_link(v: &Value, current: &str) -> Option<String> {
    let href = v["links"].as_array()?.iter().find(|l| l["rel"] == "next")?["href"].as_str()?.to_string();
    url::Url::parse(current).ok()?.join(&href).ok().map(|u| u.to_string())
}

pub fn fetch(src: &SourceDef, p: &NetPolicy) -> Result<Fetch> {
    let coll =
        src.params.get("collection").and_then(Value::as_str).ok_or_else(|| anyhow!("collection missing"))?;
    let b = base(&src.url);
    let mut q = vec![("f", "json".to_string()), ("limit", "1000".to_string())];
    if let Some(bb) = src.params.get("bbox").and_then(Value::as_array) {
        let v: Vec<String> = bb.iter().filter_map(Value::as_f64).map(|x| x.to_string()).collect();
        if v.len() == 4 {
            q.push(("bbox", v.join(",")));
        }
    }
    let mut url = with_params(&format!("{b}/collections/{coll}/items"), &q)?;
    let mut all: Vec<Value> = Vec::new();
    let mut matched = None;
    let mut pages = 0;
    let mut limit_used = 1000;
    loop {
        let res = net::get_json(&url, p);
        let (v, _) = match res {
            Err(e) if pages == 0 && format!("{e}").contains("HTTP 400") && limit_used == 1000 => {
                // Server maximum below 1000: retry with a smaller page.
                limit_used = 100;
                url = url.replace("limit=1000", "limit=100");
                continue;
            }
            r => r?,
        };
        let feats = v["features"]
            .as_array()
            .cloned()
            .ok_or_else(|| anyhow!("the collection {coll} did not return GeoJSON features"))?;
        matched = matched.or(v["numberMatched"].as_u64());
        all.extend(feats);
        pages += 1;
        match next_link(&v, &url) {
            Some(n) if n != url => url = n,
            _ => break,
        }
        if all.len() > super::MAX_SNAPSHOT_FEATURES || pages > 5000 {
            bail!(
                "the collection has more than {} features; add a bounding box",
                super::MAX_SNAPSHOT_FEATURES
            );
        }
    }
    let mut parsed = parse_geojson_features(&all, false)?;
    let unique: std::collections::HashSet<&String> = parsed.ids.iter().filter(|i| !i.is_empty()).collect();
    let complete = matched.is_none_or(|m| m == all.len() as u64) && unique.len() == all.len();
    if !complete {
        parsed.issues.push(Issue::warning(
            None,
            None,
            format!("numberMatched {:?}, received {}, unique ids {}", matched, all.len(), unique.len()),
        ));
    }
    let detail = json!({
        "service": "OGC API - Features",
        "url": b,
        "collection": coll,
        "pages": pages,
        "pageSize": limit_used,
        "numberMatched": matched,
        "received": all.len(),
        "uniqueIds": unique.len(),
        "complete": complete,
    });
    Ok(Fetch::Data { parsed, validators: Validators::default(), detail })
}

pub fn snapshot(
    store: &dyn FeatureStore,
    url: &str,
    collection: &str,
    name: Option<String>,
    bbox: Option<[f64; 4]>,
    p: &NetPolicy,
) -> Result<DatasetRecord> {
    let mut params = serde_json::Map::new();
    params.insert("collection".into(), json!(collection));
    if let Some(b) = bbox {
        params.insert("bbox".into(), json!(b));
    }
    let src = SourceDef {
        kind: "ogcapi".into(),
        url: base(url),
        params,
        refresh: Default::default(),
        read_only: true,
    };
    match fetch(&src, p)? {
        Fetch::Data { parsed, detail, .. } => create_snapshot(
            store,
            &name.unwrap_or_else(|| collection.to_string()),
            parsed,
            src,
            LineageStep::new("snapshot", detail),
        ),
        Fetch::NotModified => Err(anyhow!("unexpected not-modified")),
    }
}
