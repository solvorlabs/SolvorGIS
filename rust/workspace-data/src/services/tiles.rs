//! Raster and vector tile sources (XYZ templates, TileJSON, PMTiles), validated before use.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

use crate::{
    net::{self, NetPolicy},
    pmtiles,
};

fn sample(template: &str) -> String {
    template
        .replace("{z}", "0")
        .replace("{x}", "0")
        .replace("{y}", "0")
        .replace("{s}", "a")
        .replace("{r}", "")
}

/// XYZ raster tiles: the template must have {z}/{x}/{y} and serve images.
pub fn xyz_raster(template: &str, attribution: Option<&str>, p: &NetPolicy) -> Result<Value> {
    if !(template.contains("{z}") && template.contains("{x}") && template.contains("{y}")) {
        bail!("a tile address needs {{z}}, {{x}} and {{y}} placeholders");
    }
    let f = net::get(&sample(template), p)?;
    let ct = f.content_type.to_ascii_lowercase();
    let magic_png = f.bytes.starts_with(&[0x89, b'P', b'N', b'G']);
    let magic_jpg = f.bytes.starts_with(&[0xFF, 0xD8]);
    let magic_webp = f.bytes.len() > 12 && &f.bytes[8..12] == b"WEBP";
    if !(ct.starts_with("image/") || magic_png || magic_jpg || magic_webp) {
        bail!("the tile service returned {ct} instead of images");
    }
    Ok(json!({"kind": "xyz", "tiles": [template], "tileSize": 256, "attribution": attribution.unwrap_or("")}))
}

/// Vector tiles from an XYZ template (MVT) with an optional TileJSON for layer names.
pub fn xyz_vector(template: &str, attribution: Option<&str>, p: &NetPolicy) -> Result<Value> {
    if !(template.contains("{z}") && template.contains("{x}") && template.contains("{y}")) {
        bail!("a tile address needs {{z}}, {{x}} and {{y}} placeholders");
    }
    let f = net::get(&sample(template), p)?;
    if f.content_type.starts_with("image/") || f.content_type.starts_with("text/html") {
        bail!("the address serves {} rather than vector tiles", f.content_type);
    }
    Ok(
        json!({"kind": "vectortiles", "tiles": [template], "attribution": attribution.unwrap_or(""), "vectorLayers": []}),
    )
}

pub fn tilejson(url: &str, p: &NetPolicy) -> Result<Value> {
    let (v, _) = net::get_json(url, p)?;
    let tiles = v["tiles"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| anyhow!("the TileJSON lists no tile addresses"))?;
    let layers: Vec<Value> = v["vector_layers"].as_array().cloned().unwrap_or_default();
    let kind = if layers.is_empty() { "xyz" } else { "vectortiles" };
    Ok(json!({
        "kind": kind,
        "tiles": tiles,
        "minzoom": v["minzoom"],
        "maxzoom": v["maxzoom"],
        "bounds": v["bounds"],
        "attribution": v["attribution"],
        "vectorLayers": layers.iter().filter_map(|l| l["id"].as_str()).collect::<Vec<_>>(),
    }))
}

/// A remote PMTiles archive: verified ranges, header and metadata.
pub fn pmtiles_remote(url: &str, p: &NetPolicy) -> Result<Value> {
    let rc = net::verify_ranges(url, p)?;
    if !rc.supports_ranges {
        bail!("{} does not answer byte-range requests, which PMTiles needs", net::short(url));
    }
    let head = {
        let mut r = net::get_range(url, 0, Some(pmtiles::HEADER_LEN as u64 - 1), p)?;
        let mut b = Vec::new();
        std::io::Read::read_to_end(&mut r, &mut b)?;
        b
    };
    let h = pmtiles::Header::parse(&head)?;
    let meta = {
        let mut r = net::get_range(
            url,
            h.metadata_offset,
            Some(h.metadata_offset + h.metadata_length.max(1) - 1),
            p,
        )?;
        let mut b = Vec::new();
        std::io::Read::read_to_end(&mut r, &mut b)?;
        pmtiles::decompress(h.internal_compression, &b)
            .ok()
            .and_then(|d| serde_json::from_slice::<Value>(&d).ok())
            .unwrap_or(Value::Null)
    };
    let layers: Vec<String> = meta["vector_layers"]
        .as_array()
        .map(|a| a.iter().filter_map(|l| l["id"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    Ok(json!({
        "kind": if h.tile_type == pmtiles::TileType::Mvt { "vectortiles" } else { "xyz" },
        "pmtiles": url,
        "tileType": h.tile_type.name(),
        "minzoom": h.min_zoom,
        "maxzoom": h.max_zoom,
        "bounds": h.bounds(),
        "attribution": meta["attribution"],
        "vectorLayers": layers,
        "bytes": rc.length,
    }))
}
