//! WFS 2.0: capabilities, paged GeoJSON download, axis-order detection, complete-ID checks.

use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use serde_json::{Value, json};

use super::{Fetch, SourceDef, create_snapshot, parse_geojson_features, with_params, wms::service_exception};
use crate::{
    model::{DatasetRecord, LineageStep},
    net::{self, NetPolicy, Validators},
    store::FeatureStore,
    xml,
};

pub const DEFAULT_PAGE: u64 = 1000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureType {
    pub name: String,
    pub title: String,
    pub default_crs: Option<String>,
    pub bbox: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WfsCapabilities {
    pub version: String,
    pub title: String,
    pub types: Vec<FeatureType>,
    pub json_format: Option<String>,
    pub paging: bool,
    pub count_default: Option<u64>,
    pub getfeature_url: String,
}

pub fn capabilities(url: &str, p: &NetPolicy) -> Result<WfsCapabilities> {
    let req = with_params(
        url,
        &[
            ("SERVICE", "WFS".into()),
            ("REQUEST", "GetCapabilities".into()),
            ("ACCEPTVERSIONS", "2.0.0".into()),
        ],
    )?;
    let f = net::get(&req, p)?;
    if let Some(e) = service_exception(&f.bytes) {
        bail!("the WFS reported an error: {e}");
    }
    let doc = xml::parse(&f.bytes).map_err(|_| {
        anyhow!("{} did not return WFS capabilities (is this a WFS address?)", net::short(url))
    })?;
    if !doc.name.to_ascii_lowercase().contains("capabilities") {
        bail!("{} did not return WFS capabilities", net::short(url));
    }
    let version = doc.attr("version").unwrap_or("2.0.0").to_string();
    let mut types = Vec::new();
    let mut fts = Vec::new();
    doc.find_all("FeatureType", &mut fts);
    for ft in fts {
        let Some(name) = ft.text_of("Name") else { continue };
        let bbox = ft.child("WGS84BoundingBox").and_then(|b| {
            let lc: Vec<f64> =
                b.text_of("LowerCorner")?.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            let uc: Vec<f64> =
                b.text_of("UpperCorner")?.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            Some([*lc.first()?, *lc.get(1)?, *uc.first()?, *uc.get(1)?])
        });
        types.push(FeatureType {
            title: ft.text_of("Title").unwrap_or_else(|| name.clone()),
            name,
            default_crs: ft.text_of("DefaultCRS").or_else(|| ft.text_of("DefaultSRS")),
            bbox,
        });
    }
    // GetFeature output formats and paging constraints.
    let mut ops = Vec::new();
    doc.find_all("Operation", &mut ops);
    let getfeature = ops.iter().find(|o| o.attr("name") == Some("GetFeature"));
    let mut formats = Vec::new();
    let mut href = None;
    if let Some(op) = getfeature {
        let mut params = Vec::new();
        op.find_all("Parameter", &mut params);
        for prm in
            params.iter().filter(|p| p.attr("name").is_some_and(|n| n.eq_ignore_ascii_case("outputFormat")))
        {
            let mut vals = Vec::new();
            prm.find_all("Value", &mut vals);
            formats.extend(vals.iter().map(|v| v.text.trim().to_string()));
        }
        let mut gets = Vec::new();
        op.find_all("Get", &mut gets);
        href = gets.first().and_then(|g| g.attr("href").map(str::to_string));
    }
    let mut constraints = Vec::new();
    doc.find_all("Constraint", &mut constraints);
    let cval = |name: &str| -> Option<String> {
        constraints.iter().find(|c| c.attr("name") == Some(name)).and_then(|c| {
            c.text_of("DefaultValue").or_else(|| {
                let mut v = Vec::new();
                c.find_all("Value", &mut v);
                v.first().map(|x| x.text.trim().to_string())
            })
        })
    };
    let paging = cval("ImplementsResultPaging").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let json_format = formats
        .iter()
        .find(|f| {
            let l = f.to_ascii_lowercase();
            l == "application/json"
                || l == "json"
                || l == "geojson"
                || l.starts_with("application/geo+json")
                || l.starts_with("application/json;")
        })
        .cloned();
    Ok(WfsCapabilities {
        version,
        title: doc
            .path(&["ServiceIdentification", "Title"])
            .map(|t| t.text.trim().to_string())
            .unwrap_or_default(),
        types,
        json_format,
        paging,
        count_default: cval("CountDefault").and_then(|v| v.parse().ok()),
        getfeature_url: href.unwrap_or_else(|| url.to_string()),
    })
}

fn coords_bbox(features: &[Value]) -> Option<[f64; 4]> {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    fn walk(v: &Value, b: &mut [f64; 4]) {
        match v {
            Value::Array(a) if a.len() >= 2 && a[0].is_number() && a[1].is_number() => {
                let (x, y) = (a[0].as_f64().unwrap_or(0.0), a[1].as_f64().unwrap_or(0.0));
                *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, b)),
            _ => {}
        }
    }
    for f in features.iter().take(2000) {
        walk(&f["geometry"]["coordinates"], &mut b);
    }
    b[0].is_finite().then_some(b)
}

fn inside(a: [f64; 4], b: [f64; 4]) -> f64 {
    // Fraction of a's corners inside b (tolerant overlap measure).
    let ix = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let iy = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let area = ((a[2] - a[0]) * (a[3] - a[1])).max(1e-12);
    (ix * iy) / area
}

/// Decide whether a provider returned latitude/longitude order, using the advertised WGS84 box.
pub fn detect_swap(features: &[Value], wgs84: Option<[f64; 4]>) -> bool {
    let (Some(fb), Some(cap)) = (coords_bbox(features), wgs84) else { return false };
    let swapped = [fb[1], fb[0], fb[3], fb[2]];
    let pad = |b: [f64; 4]| [b[0] - 0.01, b[1] - 0.01, b[2] + 0.01, b[3] + 0.01];
    inside(swapped, pad(cap)) > inside(fb, pad(cap)) + 0.5
}

pub fn fetch(src: &SourceDef, p: &NetPolicy) -> Result<Fetch> {
    let type_name =
        src.params.get("typeName").and_then(Value::as_str).ok_or_else(|| anyhow!("typeName missing"))?;
    let caps = capabilities(&src.url, p)?;
    let ft = caps
        .types
        .iter()
        .find(|t| t.name == type_name)
        .ok_or_else(|| anyhow!("the WFS no longer offers {type_name}"))?
        .clone();
    let format = caps.json_format.clone().ok_or_else(|| {
        anyhow!("this WFS offers no GeoJSON output (only GML); GML-only services are not supported yet. Use the provider's OGC API Features or GeoJSON endpoint if available")
    })?;
    let page = caps.count_default.unwrap_or(DEFAULT_PAGE).clamp(10, 10_000);
    let bbox = src
        .params
        .get("bbox")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_f64).collect::<Vec<_>>());
    let mut all: Vec<Value> = Vec::new();
    let mut matched: Option<u64> = None;
    let mut pages = 0;
    loop {
        let mut q = vec![
            ("SERVICE", "WFS".to_string()),
            ("VERSION", "2.0.0".into()),
            ("REQUEST", "GetFeature".into()),
            ("TYPENAMES", type_name.into()),
            ("OUTPUTFORMAT", format.clone()),
            ("SRSNAME", "EPSG:4326".into()),
        ];
        if caps.paging {
            q.push(("COUNT", page.to_string()));
            q.push(("STARTINDEX", all.len().to_string()));
        }
        if let Some(b) = &bbox
            && b.len() == 4
        {
            q.push(("BBOX", format!("{},{},{},{},urn:ogc:def:crs:OGC:1.3:CRS84", b[0], b[1], b[2], b[3])));
        }
        let url = with_params(&caps.getfeature_url, &q)?;
        let f = net::get(&url, p)?;
        if let Some(e) = service_exception(&f.bytes) {
            bail!("the WFS reported an error: {e}");
        }
        let v: Value = serde_json::from_slice(&f.bytes)
            .map_err(|_| anyhow!("the WFS did not return GeoJSON for {type_name}"))?;
        let feats = v["features"].as_array().cloned().unwrap_or_default();
        matched = matched.or_else(|| v["numberMatched"].as_u64().or_else(|| v["totalFeatures"].as_u64()));
        let n = feats.len() as u64;
        all.extend(feats);
        pages += 1;
        if !caps.paging || n < page || matched.is_some_and(|m| all.len() as u64 >= m) || n == 0 {
            break;
        }
        if all.len() > super::MAX_SNAPSHOT_FEATURES || pages > 1000 {
            bail!("the layer has more than {} features; add a bounding box", super::MAX_SNAPSHOT_FEATURES);
        }
    }
    let swap = detect_swap(&all, ft.bbox);
    let mut parsed = parse_geojson_features(&all, swap)?;
    let unique: std::collections::HashSet<&String> = parsed.ids.iter().filter(|i| !i.is_empty()).collect();
    let complete = matched.is_none_or(|m| m == all.len() as u64)
        && unique.len() == parsed.ids.iter().filter(|i| !i.is_empty()).count();
    if !complete {
        parsed.issues.push(crate::model::Issue::warning(
            None,
            None,
            format!(
                "the service reported {} features but returned {} ({} unique ids)",
                matched.map(|m| m.to_string()).unwrap_or("?".into()),
                all.len(),
                unique.len()
            ),
        ));
        if !caps.paging && matched.is_some_and(|m| m > all.len() as u64) {
            bail!(
                "the WFS does not support paging and returned only part of {type_name} ({} of {}); add a bounding box",
                all.len(),
                matched.unwrap_or(0)
            );
        }
    }
    let detail = json!({
        "service": "WFS",
        "url": src.url,
        "typeName": type_name,
        "version": caps.version,
        "outputFormat": format,
        "pages": pages,
        "pageSize": page,
        "numberMatched": matched,
        "complete": complete,
        "axisOrder": if swap { "lat/lon (swapped to lon/lat)" } else { "lon/lat" },
    });
    Ok(Fetch::Data { parsed, validators: Validators::default(), detail })
}

pub fn snapshot(
    store: &dyn FeatureStore,
    url: &str,
    type_name: &str,
    name: Option<String>,
    bbox: Option<[f64; 4]>,
    p: &NetPolicy,
) -> Result<DatasetRecord> {
    let mut params = serde_json::Map::new();
    params.insert("typeName".into(), json!(type_name));
    if let Some(b) = bbox {
        params.insert("bbox".into(), json!(b));
    }
    let src = SourceDef {
        kind: "wfs".into(),
        url: url.into(),
        params,
        refresh: Default::default(),
        read_only: true,
    };
    match fetch(&src, p)? {
        Fetch::Data { parsed, detail, .. } => {
            let name = name.unwrap_or_else(|| type_name.rsplit(':').next().unwrap_or(type_name).to_string());
            create_snapshot(store, &name, parsed, src, LineageStep::new("snapshot", detail))
        }
        Fetch::NotModified => Err(anyhow!("unexpected not-modified")),
    }
}
