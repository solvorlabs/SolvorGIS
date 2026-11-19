//! WMS: capabilities and a tiled GetMap source (EPSG:3857 tiles for the map).

use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use serde_json::{Value, json};

use super::with_params;
use crate::{
    net::{self, NetPolicy},
    xml,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WmsLayer {
    pub name: String,
    pub title: String,
    pub crs: Vec<String>,
    /// [w, s, e, n] in degrees.
    pub bbox: Option<[f64; 4]>,
    pub styles: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WmsCapabilities {
    pub version: String,
    pub title: String,
    pub formats: Vec<String>,
    pub layers: Vec<WmsLayer>,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub getmap_url: String,
}

/// Raise a readable error for OGC service exception documents.
pub fn service_exception(bytes: &[u8]) -> Option<String> {
    let doc = xml::parse(bytes).ok()?;
    if !doc.name.to_ascii_lowercase().contains("exception") {
        return None;
    }
    let mut ex = Vec::new();
    doc.find_all("ServiceException", &mut ex);
    doc.find_all("ExceptionText", &mut ex);
    let msg = ex
        .iter()
        .map(|n| n.text.trim().to_string())
        .find(|t| !t.is_empty())
        .unwrap_or_else(|| "unknown error".into());
    Some(msg)
}

fn walk(n: &xml::Node, inherited: &[String], out: &mut Vec<WmsLayer>, depth: usize) {
    if depth > 16 {
        return;
    }
    let mut crs: Vec<String> = inherited.to_vec();
    for c in n.children_named("CRS").chain(n.children_named("SRS")) {
        for code in c.text.split_whitespace() {
            if !crs.iter().any(|x| x.eq_ignore_ascii_case(code)) {
                crs.push(code.to_string());
            }
        }
    }
    if let Some(name) = n.text_of("Name") {
        let bbox = n
            .child("EX_GeographicBoundingBox")
            .and_then(|b| {
                Some([
                    b.text_of("westBoundLongitude")?.parse().ok()?,
                    b.text_of("southBoundLatitude")?.parse().ok()?,
                    b.text_of("eastBoundLongitude")?.parse().ok()?,
                    b.text_of("northBoundLatitude")?.parse().ok()?,
                ])
            })
            .or_else(|| {
                n.child("LatLonBoundingBox").and_then(|b| {
                    Some([
                        b.attr("minx")?.parse().ok()?,
                        b.attr("miny")?.parse().ok()?,
                        b.attr("maxx")?.parse().ok()?,
                        b.attr("maxy")?.parse().ok()?,
                    ])
                })
            });
        out.push(WmsLayer {
            title: n.text_of("Title").unwrap_or_else(|| name.clone()),
            name,
            crs: crs.clone(),
            bbox,
            styles: n.children_named("Style").filter_map(|s| s.text_of("Name")).collect(),
        });
    }
    for c in n.children_named("Layer") {
        walk(c, &crs, out, depth + 1);
    }
}

pub fn capabilities(url: &str, p: &NetPolicy) -> Result<WmsCapabilities> {
    let req = with_params(
        url,
        &[("SERVICE", "WMS".into()), ("REQUEST", "GetCapabilities".into()), ("VERSION", "1.3.0".into())],
    )?;
    let f = net::get(&req, p)?;
    if let Some(e) = service_exception(&f.bytes) {
        bail!("the WMS reported an error: {e}");
    }
    let doc = xml::parse(&f.bytes).map_err(|_| {
        anyhow!("{} did not return WMS capabilities (is this a WMS address?)", net::short(url))
    })?;
    if !doc.name.to_ascii_lowercase().contains("capabilities") {
        bail!("{} did not return WMS capabilities", net::short(url));
    }
    let version = doc.attr("version").unwrap_or("1.3.0").to_string();
    let cap =
        doc.child("Capability").ok_or_else(|| anyhow!("WMS capabilities without a Capability section"))?;
    let getmap = cap.path(&["Request", "GetMap"]).ok_or_else(|| anyhow!("the WMS does not offer GetMap"))?;
    let formats = getmap.children_named("Format").map(|f| f.text.trim().to_string()).collect();
    let mut href = None;
    let mut res = Vec::new();
    getmap.find_all("OnlineResource", &mut res);
    for r in res {
        if let Some(h) = r.attr("href") {
            href = Some(h.to_string());
            break;
        }
    }
    let svc = doc.child("Service");
    let mut layers = Vec::new();
    for l in cap.children_named("Layer") {
        walk(l, &[], &mut layers, 0);
    }
    if layers.is_empty() {
        bail!("the WMS lists no named layers");
    }
    Ok(WmsCapabilities {
        version,
        title: svc.and_then(|s| s.text_of("Title")).unwrap_or_default(),
        formats,
        layers,
        max_width: svc.and_then(|s| s.text_of("MaxWidth")).and_then(|v| v.parse().ok()),
        max_height: svc.and_then(|s| s.text_of("MaxHeight")).and_then(|v| v.parse().ok()),
        getmap_url: href.unwrap_or_else(|| url.to_string()),
    })
}

/// A MapLibre raster source for one WMS layer, with readable errors for what the map cannot use.
pub fn layer_source(caps: &WmsCapabilities, layer: &str, style: Option<&str>, url: &str) -> Result<Value> {
    let l = caps
        .layers
        .iter()
        .find(|l| l.name == layer)
        .ok_or_else(|| anyhow!("the WMS has no layer named {layer}"))?;
    let mercator = l
        .crs
        .iter()
        .find(|c| matches!(c.to_ascii_uppercase().as_str(), "EPSG:3857" | "EPSG:900913" | "EPSG:102100"));
    let Some(code) = mercator else {
        bail!(
            "the WMS layer {layer} is not offered in Web Mercator (EPSG:3857), which the map needs. It offers: {}",
            l.crs.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
        );
    };
    if caps.max_width.is_some_and(|w| w < 256) || caps.max_height.is_some_and(|h| h < 256) {
        bail!("the WMS limits images to less than 256 pixels, which is too small for map tiles");
    }
    let format = ["image/png", "image/png8", "image/jpeg", "image/webp"]
        .into_iter()
        .find(|f| caps.formats.iter().any(|x| x.eq_ignore_ascii_case(f)))
        .ok_or_else(|| anyhow!("the WMS offers no PNG, JPEG or WebP images ({})", caps.formats.join(", ")))?;
    let v13 = caps.version.starts_with("1.3");
    let base = with_params(
        &caps.getmap_url,
        &[
            ("SERVICE", "WMS".into()),
            ("VERSION", if v13 { "1.3.0" } else { "1.1.1" }.into()),
            ("REQUEST", "GetMap".into()),
            ("LAYERS", layer.into()),
            ("STYLES", style.unwrap_or("").into()),
            ("FORMAT", format.into()),
            ("TRANSPARENT", "TRUE".into()),
            ("WIDTH", "256".into()),
            ("HEIGHT", "256".into()),
            (if v13 { "CRS" } else { "SRS" }, code.to_uppercase()),
        ],
    )?;
    // MapLibre substitutes {bbox-epsg-3857}; Web Mercator is x/y in every WMS version.
    let tiles = format!("{base}&BBOX={{bbox-epsg-3857}}");
    Ok(json!({
        "kind": "wms",
        "url": url,
        "layer": layer,
        "title": l.title,
        "style": style,
        "format": format,
        "version": caps.version,
        "tiles": [tiles],
        "tileSize": 256,
        "bounds": l.bbox,
        "crs": code.to_uppercase(),
    }))
}

/// Request one tile of the source to prove GetMap works before the layer is added.
pub fn check_getmap(source: &Value, p: &NetPolicy) -> Result<()> {
    let tpl = source["tiles"][0].as_str().ok_or_else(|| anyhow!("no tile template"))?;
    let b = source["bounds"].as_array().and_then(|a| {
        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?, a.get(3)?.as_f64()?])
    });
    let (cx, cy) = b.map(|b| ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0)).unwrap_or((0.0, 0.0));
    let r = 6_378_137.0_f64;
    let x = r * cx.to_radians();
    let y = r * ((std::f64::consts::FRAC_PI_4 + cy.to_radians() / 2.0).tan()).ln();
    let d = 2000.0;
    let url = tpl.replace("{bbox-epsg-3857}", &format!("{},{},{},{}", x - d, y - d, x + d, y + d));
    let f = net::get(&url, p)?;
    if !f.content_type.starts_with("image/") {
        let why = service_exception(&f.bytes)
            .unwrap_or_else(|| format!("returned {} instead of an image", f.content_type));
        bail!("GetMap failed: {why}");
    }
    Ok(())
}
