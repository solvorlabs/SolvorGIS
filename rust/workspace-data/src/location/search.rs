//! Forward search (places, POIs, addresses, streets, administrative areas, categories) and
//! reverse lookup on a regional search index built by [`super::index`].
//!
//! **Ranking.** Candidates come from FTS5 (every query word must match, the last one as a
//! prefix). Each candidate gets a *match quality* from comparing the normalized query with its
//! normalized name, aliases and address (exact name 1.0, exact alias 0.95, name prefix 0.9, all
//! words in the name 0.8, all words across name and aliases 0.75, words across name and address
//! 0.7), a *feature-class prior* (city 1.0 … address 0.5) and, when a vicinity point is given, a
//! distance factor 1 / (1 + d / 3 km). The score is 0.6·quality + 0.25·class + 0.15·vicinity
//! (0.7·quality + 0.3·class without a vicinity). Ties break on distance, then name.
//!
//! **Addresses.** A query with a house number (`Oude Delft 95`) looks for that exact number on a
//! matching street. When the number is not mapped, the street is returned with
//! `partial = "house number 95 was not found …"` and `matchQuality` 0.6, never a made-up point.
//!
//! **Reverse.** Nearest entries by geodesic distance (points) or distance to the street line
//! (local equirectangular projection, < 0.1 % error within a few km), with category and kind
//! filters, a radius, and the administrative areas that contain the point (exact
//! point-in-polygon on the full boundary).

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Mutex,
};

use anyhow::{Context, Result, bail};
use gdal::vector::Geometry;
use rusqlite::{Connection, OpenFlags, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    LocationError,
    index::{SCHEMA_VERSION, admin_label, category_label, place_label},
    normalize::{is_housenumber, normalize, postcode_at, tokens},
};

pub struct SearchIndex {
    conn: Mutex<Connection>,
    pub region: String,
    pub bbox: [f64; 4],
    pub osm_revision: String,
    pub osm_timestamp: String,
    /// Data set version the index belongs to (for provenance).
    pub dataset_version: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchQuery {
    pub q: String,
    /// [lon, lat] to rank nearby results higher (and to sort category results).
    #[serde(default)]
    pub near: Option<[f64; 2]>,
    #[serde(default)]
    pub limit: Option<usize>,
    /// Restrict to kinds: place, poi, address, street, admin.
    #[serde(default)]
    pub kinds: Option<Vec<String>>,
    /// Category search radius around `near` (metres).
    #[serde(default)]
    pub radius_m: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Provenance {
    pub source: &'static str,
    pub licence: &'static str,
    pub osm_type: String,
    pub osm_id: i64,
    pub url: String,
    pub revision: String,
    pub timestamp: String,
    pub dataset_version: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub id: i64,
    pub kind: String,
    pub class: String,
    /// Human category ("Café", "Municipality", "Street", "Address").
    pub category: String,
    /// Display name in its original spelling.
    pub name: String,
    /// Name plus context ("Oude Delft 95, 2611 BD Delft").
    pub label: String,
    pub context: String,
    /// Which field matched: name, alias:<key>, address, category.
    pub matched: String,
    pub match_quality: f64,
    pub score: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial: Option<String>,
    pub aliases: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub street: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub housenumber: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postcode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    pub lon: f64,
    pub lat: f64,
    pub bbox: [f64; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_m: Option<f64>,
    /// Data set layer and feature id holding the same feature (for highlighting).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<FeatureRef>,
    pub provenance: Provenance,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FeatureRef {
    pub layer: String,
    pub id: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub region: String,
    pub bbox: [f64; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inside: Option<bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Parsed {
    pub words: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub housenumber: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postcode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub query: String,
    pub parsed: Parsed,
    pub hits: Vec<Hit>,
    pub coverage: Coverage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverseQuery {
    pub lon: f64,
    pub lat: f64,
    /// address, poi, street, place (default: address, poi, street).
    #[serde(default)]
    pub kinds: Option<Vec<String>>,
    /// Category term or OSM class (`pharmacy`, `amenity=pharmacy`).
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub radius_m: Option<f64>,
    #[serde(default)]
    pub limit: Option<usize>,
    /// m | km | mi (display units of `distance`).
    #[serde(default)]
    pub units: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AdminHit {
    pub id: i64,
    pub name: String,
    pub level: i64,
    pub category: String,
    pub bbox: [f64; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<FeatureRef>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Near {
    #[serde(flatten)]
    pub hit: Hit,
    /// Distance in the requested units.
    pub distance: f64,
    pub units: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReverseResult {
    pub lon: f64,
    pub lat: f64,
    pub coverage: Coverage,
    /// Administrative areas containing the point, country first.
    pub admin: Vec<AdminHit>,
    pub nearest: Vec<Near>,
    /// "straight line" (or "route" when re-ranked by the routing service).
    pub ranked_by: String,
    pub radius_m: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone)]
struct Row {
    id: i64,
    kind: String,
    class: String,
    name: String,
    aliases: Vec<Value>,
    street: Option<String>,
    housenumber: Option<String>,
    postcode: Option<String>,
    city: Option<String>,
    lon: f64,
    lat: f64,
    bbox: [f64; 4],
    importance: f64,
    osm_type: String,
    osm_id: i64,
    feature_id: i64,
    layer: Option<String>,
    admin_level: Option<i64>,
}

const COLS: &str = "id, kind, class, name, aliases, street, housenumber, postcode, city, lon, lat, minx, miny, maxx, maxy, importance, osm_type, osm_id, feature_id, layer, admin_level";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    let aliases: String = r.get(4)?;
    Ok(Row {
        id: r.get(0)?,
        kind: r.get(1)?,
        class: r.get(2)?,
        name: r.get(3)?,
        aliases: serde_json::from_str(&aliases).unwrap_or_default(),
        street: r.get(5)?,
        housenumber: r.get(6)?,
        postcode: r.get(7)?,
        city: r.get(8)?,
        lon: r.get(9)?,
        lat: r.get(10)?,
        bbox: [r.get(11)?, r.get(12)?, r.get(13)?, r.get(14)?],
        importance: r.get(15)?,
        osm_type: r.get(16)?,
        osm_id: r.get(17)?,
        feature_id: r.get(18)?,
        layer: r.get(19)?,
        admin_level: r.get(20)?,
    })
}

/// Geodesic distance in metres (Karney).
pub fn geodesic_m(a: [f64; 2], b: [f64; 2]) -> f64 {
    let g = geographiclib_rs::Geodesic::wgs84();
    geographiclib_rs::InverseGeodesic::<f64>::inverse(&g, a[1], a[0], b[1], b[0])
}

/// Distance from a point to a (multi)line in metres, in a local equirectangular projection.
fn line_distance_m(p: [f64; 2], g: &Geometry) -> f64 {
    let kx = 111_320.0 * p[1].to_radians().cos();
    let ky = 110_574.0;
    let mut best = f64::INFINITY;
    let mut visit = |g: &Geometry| {
        let n = g.point_count();
        for i in 1..n {
            let (x0, y0, _) = g.get_point(i as i32 - 1);
            let (x1, y1, _) = g.get_point(i as i32);
            let (ax, ay) = ((x0 - p[0]) * kx, (y0 - p[1]) * ky);
            let (bx, by) = ((x1 - p[0]) * kx, (y1 - p[1]) * ky);
            let (dx, dy) = (bx - ax, by - ay);
            let len2 = dx * dx + dy * dy;
            let t = if len2 > 0.0 { (-(ax * dx + ay * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let (cx, cy) = (ax + t * dx, ay + t * dy);
            best = best.min(cx.hypot(cy));
        }
        if n == 1 {
            let (x0, y0, _) = g.get_point(0);
            best = best.min(((x0 - p[0]) * kx).hypot((y0 - p[1]) * ky));
        }
    };
    let parts = g.geometry_count();
    if parts == 0 {
        visit(g);
    } else {
        for i in 0..parts {
            visit(&g.get_geometry(i));
        }
    }
    best
}

fn kind_label(r: &Row) -> String {
    match r.kind.as_str() {
        "poi" => category_label(&r.class),
        "place" => place_label(&r.class).into(),
        "admin" => admin_label(r.admin_level.unwrap_or(0)).into(),
        "street" => "Street".into(),
        _ => "Address".into(),
    }
}

fn address_line(r: &Row) -> String {
    let mut s = String::new();
    if let (Some(st), Some(hn)) = (&r.street, &r.housenumber) {
        s.push_str(&format!("{st} {hn}"));
    }
    let tail: Vec<&str> = [r.postcode.as_deref(), r.city.as_deref()].into_iter().flatten().collect();
    if !tail.is_empty() {
        if !s.is_empty() {
            s.push_str(", ");
        }
        s.push_str(&tail.join(" "));
    }
    s
}

impl SearchIndex {
    /// Open an index read-only and check it against the catalogue product: schema version and
    /// OSM revision must match, otherwise the index is refused (it belongs to another build).
    pub fn open(path: &Path, expect_revision: Option<&str>, dataset_version: &str) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("open search index {}", path.display()))?;
        let meta: HashMap<String, String> = {
            let mut st = conn.prepare("SELECT key, value FROM meta")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let schema: u32 = meta.get("schema_version").and_then(|v| v.parse().ok()).unwrap_or(0);
        if schema != SCHEMA_VERSION {
            bail!("search index schema {schema} is not supported (this build reads {SCHEMA_VERSION})");
        }
        let rev = meta.get("osm_revision").cloned().unwrap_or_default();
        if let Some(e) = expect_revision
            && e != rev
        {
            bail!("search index was built from {rev}, but the catalogue lists {e}");
        }
        let bbox: [f64; 4] = serde_json::from_str(meta.get("bbox").map(String::as_str).unwrap_or("[]"))
            .context("search index has no bounds")?;
        Ok(Self {
            conn: Mutex::new(conn),
            region: meta.get("region").cloned().unwrap_or_default(),
            bbox,
            osm_revision: rev,
            osm_timestamp: meta.get("osm_timestamp").cloned().unwrap_or_default(),
            dataset_version: dataset_version.into(),
        })
    }

    fn coverage(&self, inside: Option<bool>) -> Coverage {
        Coverage { region: self.region.clone(), bbox: self.bbox, inside }
    }

    pub fn covers(&self, lon: f64, lat: f64) -> bool {
        lon >= self.bbox[0] && lon <= self.bbox[2] && lat >= self.bbox[1] && lat <= self.bbox[3]
    }

    fn provenance(&self, r: &Row) -> Provenance {
        Provenance {
            source: "OpenStreetMap",
            licence: "ODbL-1.0",
            osm_type: r.osm_type.clone(),
            osm_id: r.osm_id,
            url: format!("https://www.openstreetmap.org/{}/{}", r.osm_type, r.osm_id),
            revision: self.osm_revision.clone(),
            timestamp: self.osm_timestamp.clone(),
            dataset_version: self.dataset_version.clone(),
        }
    }

    fn hit(
        &self,
        r: &Row,
        matched: &str,
        quality: f64,
        score: f64,
        partial: Option<String>,
        distance: Option<f64>,
    ) -> Hit {
        let category = kind_label(r);
        let addr = address_line(r);
        let context = match r.kind.as_str() {
            "address" => {
                [r.postcode.as_deref(), r.city.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ")
            }
            "street" | "place" => {
                r.city.clone().filter(|c| normalize(c) != normalize(&r.name)).unwrap_or_default()
            }
            "poi" if !addr.is_empty() => addr.clone(),
            "poi" => r.city.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let label = if context.is_empty() { r.name.clone() } else { format!("{}, {}", r.name, context) };
        Hit {
            id: r.id,
            kind: r.kind.clone(),
            class: r.class.clone(),
            category,
            name: r.name.clone(),
            label,
            context,
            matched: matched.into(),
            match_quality: (quality * 1000.0).round() / 1000.0,
            score: (score * 1000.0).round() / 1000.0,
            partial,
            aliases: r.aliases.clone(),
            street: r.street.clone(),
            housenumber: r.housenumber.clone(),
            postcode: r.postcode.clone(),
            city: r.city.clone(),
            lon: r.lon,
            lat: r.lat,
            bbox: r.bbox,
            distance_m: distance.map(|d| (d * 10.0).round() / 10.0),
            feature: r.layer.clone().map(|layer| FeatureRef { layer, id: r.feature_id }),
            provenance: self.provenance(r),
        }
    }

    fn rows(&self, sql: &str, args: Vec<rusqlite::types::Value>) -> Result<Vec<Row>> {
        let c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut st = c.prepare_cached(sql)?;
        let rows = st.query_map(params_from_iter(args), row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    fn geometry(&self, id: i64) -> Option<Geometry> {
        let c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut query = c.prepare_cached("SELECT wkb FROM geoms WHERE id = ?1").ok()?;
        let wkb: Vec<u8> = query.query_row([id], |r| r.get(0)).ok()?;
        drop(query);
        drop(c);
        Geometry::from_wkb(&wkb).ok()
    }

    /// Category classes for a normalized term ("apotheek" → amenity=pharmacy), or an explicit
    /// `key=value`.
    pub fn category_classes(&self, term: &str) -> Vec<String> {
        if term.contains('=') {
            return vec![term.trim().to_string()];
        }
        let n = normalize(term);
        let c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(mut st) =
            c.prepare_cached("SELECT DISTINCT class FROM categories WHERE term = ?1 ORDER BY class")
        else {
            return vec![];
        };
        st.query_map([n], |r| r.get::<_, String>(0)).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    pub fn search(&self, q: &SearchQuery) -> Result<SearchResult, LocationError> {
        let text = q.q.trim();
        if text.is_empty() {
            return Err(LocationError::invalid("type a place, address or category to search for"));
        }
        if text.chars().count() > 200 {
            return Err(LocationError::invalid("the search text is too long (200 characters at most)"));
        }
        let limit = q.limit.unwrap_or(10).clamp(1, 50);
        let all = tokens(text);
        // Structure: postcode, house number, remaining words.
        let mut words: Vec<String> = Vec::new();
        let mut postcode = None;
        let mut hn: Option<String> = None;
        let mut i = 0;
        while i < all.len() {
            if postcode.is_none()
                && let Some((pc, n)) = postcode_at(&all, i)
            {
                postcode = Some(pc);
                i += n;
                continue;
            }
            let t = &all[i];
            if hn.is_none() && is_housenumber(t) && !words.is_empty() {
                // "95 a" → 95a
                let mut h = t.clone();
                if let Some(next) = all.get(i + 1)
                    && next.len() == 1
                    && next.chars().all(|c| c.is_ascii_alphabetic())
                {
                    h.push_str(next);
                    i += 1;
                }
                hn = Some(h);
                i += 1;
                continue;
            }
            words.push(t.clone());
            i += 1;
        }
        let joined = words.join(" ");
        let category = {
            let classes = self.category_classes(&joined);
            (!classes.is_empty() && hn.is_none()).then_some(classes)
        };
        let parsed = Parsed {
            words: words.clone(),
            housenumber: hn.clone(),
            postcode: postcode.clone(),
            category: category.as_ref().map(|c| c.join(",")),
        };
        let kinds_ok = |k: &str| q.kinds.as_ref().is_none_or(|ks| ks.iter().any(|x| x == k));
        let mut hits: Vec<Hit> = Vec::new();
        if let Some(classes) = &category {
            // Category (nearby) search: POIs of the classes, nearest first around `near`.
            let center =
                q.near.unwrap_or([(self.bbox[0] + self.bbox[2]) / 2.0, (self.bbox[1] + self.bbox[3]) / 2.0]);
            let radius = q.radius_m.unwrap_or(if q.near.is_some() { 2000.0 } else { 1e9 });
            let ph = classes.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let args = classes.iter().map(|c| rusqlite::types::Value::Text(c.clone())).collect();
            let rows = self
                .rows(&format!("SELECT {COLS} FROM entries WHERE kind = 'poi' AND class IN ({ph})"), args)
                .map_err(LocationError::internal)?;
            let mut scored: Vec<(f64, Row)> = rows
                .into_iter()
                .map(|r| (geodesic_m(center, [r.lon, r.lat]), r))
                .filter(|(d, _)| *d <= radius)
                .collect();
            scored.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.name.cmp(&b.1.name)));
            for (d, r) in scored.into_iter().take(limit) {
                let f = 1.0 / (1.0 + d / 3000.0);
                // The whole query is a category term: these are what was asked for.
                hits.push(self.hit(
                    &r,
                    "category",
                    0.95,
                    0.95 * 0.6 + 0.25 * r.importance + 0.15 * f,
                    None,
                    Some(d),
                ));
            }
        }
        if words.is_empty() && postcode.is_none() {
            return Ok(self.finish(text, parsed, hits, limit));
        }
        // Text candidates.
        let mut fts_terms: Vec<String> =
            words.iter().map(|w| format!("\"{}\"", w.replace('"', ""))).collect();
        if let Some(last) = fts_terms.last_mut() {
            last.push('*');
        }
        if let Some(pc) = &postcode {
            fts_terms.push(format!("\"{pc}\""));
        }
        // Two candidate sets: words in the name or aliases (the most relevant, never crowded
        // out), and words anywhere including address and category text. In a city every address
        // contains the city name, so the second set alone can drop the street a house-number
        // query needs.
        let word_terms: Vec<&String> = fts_terms.iter().take(words.len()).collect();
        let name_expr = (!word_terms.is_empty()).then(|| {
            format!(
                "{{name aliases}} : ({})",
                word_terms.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(" AND ")
            )
        });
        let all_expr = format!("{{name aliases address category}} : ({})", fts_terms.join(" AND "));
        let mut rows: Vec<Row> = Vec::new();
        let mut seen = HashSet::new();
        for expr in name_expr.into_iter().chain(std::iter::once(all_expr)) {
            let got = self
                .rows(
                    &format!("SELECT {COLS} FROM entries WHERE id IN (SELECT rowid FROM entries_fts WHERE entries_fts MATCH ?1 ORDER BY rank LIMIT 600)"),
                    vec![rusqlite::types::Value::Text(expr)],
                )
                .map_err(|e| LocationError::invalid(format!("search failed: {e}")))?;
            for r in got {
                if seen.insert(r.id) {
                    rows.push(r);
                }
            }
        }
        let qn = &joined;
        let hn_norm = hn.as_ref().map(|h| h.replace(' ', ""));
        let mut street_partial: Vec<Row> = Vec::new();
        let mut exact_address = false;
        let words_in = |hay: &[&str]| {
            words.iter().enumerate().all(|(k, w)| {
                if k + 1 == words.len() {
                    hay.iter().any(|h| h.starts_with(w.as_str()))
                } else {
                    hay.contains(&w.as_str())
                }
            })
        };
        for r in rows {
            if !kinds_ok(&r.kind) {
                continue;
            }
            // Address points answer house-number and postcode queries; otherwise the street
            // stands for them (hundreds of "Street 1, 2, 3…" rows would bury everything else).
            if r.kind == "address" && hn.is_none() && postcode.is_none() {
                continue;
            }
            if let Some(pc) = &postcode
                && r.kind == "address"
                && r.postcode.as_deref().map(|p| normalize(p).replace(' ', "")).as_deref()
                    != Some(pc.as_str())
            {
                continue;
            }
            // A house number decides the address score before name, alias or category scoring.
            let (quality, matched) = if let Some(h) = &hn_norm {
                match r.kind.as_str() {
                    "address" | "poi" => {
                        let rh = r.housenumber.as_deref().map(|x| normalize(x).replace(' ', ""));
                        if rh.as_ref() != Some(h) {
                            continue;
                        }
                        let street_n = r.street.as_deref().map(normalize).unwrap_or_default();
                        let street_city =
                            format!("{street_n} {}", r.city.as_deref().map(normalize).unwrap_or_default());
                        if !words_in(&street_city.split(' ').collect::<Vec<_>>()) {
                            continue;
                        }
                        exact_address = true;
                        (if &street_n == qn { 1.0 } else { 0.92 }, "address".into())
                    }
                    "street" => {
                        let name = normalize(&r.name);
                        if &name == qn || words_in(&name.split(' ').collect::<Vec<_>>()) {
                            street_partial.push(r);
                        }
                        continue;
                    }
                    _ => continue,
                }
            } else {
                let name_n = normalize(&r.name);
                let name_toks: Vec<&str> = name_n.split(' ').collect();
                if !qn.is_empty() && &name_n == qn {
                    (1.0, "name".to_string())
                } else if let Some(k) = r.aliases.iter().find_map(|a| {
                    let v = normalize(a["value"].as_str().unwrap_or(""));
                    (&v == qn).then(|| a["key"].as_str().unwrap_or("alias"))
                }) {
                    (0.95, format!("alias:{k}"))
                } else if !qn.is_empty() && name_n.starts_with(qn) {
                    (0.9, "name".into())
                } else if !words.is_empty() && words_in(&name_toks) {
                    (0.8, "name".into())
                } else if !words.is_empty()
                    && r.aliases.iter().any(|a| {
                        let v = normalize(a["value"].as_str().unwrap_or(""));
                        words_in(&v.split(' ').collect::<Vec<_>>())
                    })
                {
                    (0.75, "alias".into())
                } else {
                    let addr_n = normalize(&format!(
                        "{} {} {}",
                        r.street.as_deref().unwrap_or(""),
                        r.postcode.as_deref().unwrap_or(""),
                        r.city.as_deref().unwrap_or("")
                    ));
                    let mut all_toks = name_toks.clone();
                    all_toks.extend(addr_n.split(' '));
                    if words_in(&all_toks) || (postcode.is_some() && words.is_empty()) {
                        (0.7, "address".into())
                    } else {
                        // Some words matched the category text (e.g. "museum prinsenhof").
                        let in_name = words
                            .iter()
                            .filter(|w| name_toks.iter().any(|t| t.starts_with(w.as_str())))
                            .count();
                        (0.5 + 0.25 * in_name as f64 / words.len().max(1) as f64, "category".into())
                    }
                }
            };
            let d = q.near.map(|n| geodesic_m(n, [r.lon, r.lat]));
            let score = match d {
                Some(d) => 0.6 * quality + 0.25 * r.importance + 0.15 / (1.0 + d / 3000.0),
                None => 0.7 * quality + 0.3 * r.importance,
            };
            hits.push(self.hit(&r, &matched, quality, score, None, d));
        }
        if !exact_address && let Some(h) = &hn {
            for r in street_partial {
                let d = q.near.map(|n| geodesic_m(n, [r.lon, r.lat]));
                let quality = 0.6;
                let score = match d {
                    Some(d) => 0.6 * quality + 0.25 * r.importance + 0.15 / (1.0 + d / 3000.0),
                    None => 0.7 * quality + 0.3 * r.importance,
                };
                let msg = format!(
                    "House number {h} is not mapped on {}{}; showing the street instead.",
                    r.name,
                    r.city.as_deref().map(|c| format!(" ({c})")).unwrap_or_default()
                );
                hits.push(self.hit(&r, "name", quality, score, Some(msg), d));
            }
        }
        Ok(self.finish(text, parsed, hits, limit))
    }

    fn finish(&self, text: &str, parsed: Parsed, mut hits: Vec<Hit>, limit: usize) -> SearchResult {
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(a.distance_m.unwrap_or(0.0).total_cmp(&b.distance_m.unwrap_or(0.0)))
                .then(a.name.cmp(&b.name))
                .then(a.id.cmp(&b.id))
        });
        // De-duplicate: the same named thing mapped twice (node and area, split streets).
        let mut kept: Vec<Hit> = Vec::new();
        for h in hits {
            let dup = kept.iter().any(|k| {
                k.id == h.id
                    || (normalize(&k.name) == normalize(&h.name)
                        && k.kind == h.kind
                        && k.housenumber == h.housenumber
                        && geodesic_m([k.lon, k.lat], [h.lon, h.lat])
                            < if h.kind == "place" { 2000.0 } else { 60.0 })
            });
            if !dup {
                kept.push(h);
            }
            if kept.len() >= limit {
                break;
            }
        }
        let message = kept.is_empty().then(|| {
            format!(
                "No match for “{text}” in the installed search region ({}). Places outside this region are not covered: download a package or data set that covers them.",
                self.region
            )
        });
        SearchResult { query: text.into(), parsed, hits: kept, coverage: self.coverage(None), message }
    }

    /// Administrative areas containing a point, country first.
    pub fn admin_at(&self, lon: f64, lat: f64) -> Result<Vec<AdminHit>> {
        let rows = self.rows(
            &format!(
                "SELECT {COLS} FROM entries WHERE kind = 'admin' AND id IN (SELECT id FROM entries_rtree WHERE minx <= ?1 AND maxx >= ?1 AND miny <= ?2 AND maxy >= ?2)"
            ),
            vec![rusqlite::types::Value::Real(lon), rusqlite::types::Value::Real(lat)],
        )?;
        let p = Geometry::from_wkt(&format!("POINT({lon} {lat})"))?;
        let mut out: Vec<AdminHit> = rows
            .into_iter()
            .filter(|r| self.geometry(r.id).is_some_and(|g| g.contains(&p)))
            .map(|r| AdminHit {
                id: r.id,
                name: r.name.clone(),
                level: r.admin_level.unwrap_or(0),
                category: admin_label(r.admin_level.unwrap_or(0)).into(),
                bbox: r.bbox,
                feature: r.layer.clone().map(|layer| FeatureRef { layer, id: r.feature_id }),
            })
            .collect();
        out.sort_by(|a, b| a.level.cmp(&b.level).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    pub fn reverse(&self, q: &ReverseQuery) -> Result<ReverseResult, LocationError> {
        if !(-90.0..=90.0).contains(&q.lat) || !(-180.0..=180.0).contains(&q.lon) {
            return Err(LocationError::invalid("the point is outside the valid coordinate range"));
        }
        let units = q.units.clone().unwrap_or_else(|| "m".into());
        let factor = match units.as_str() {
            "m" => 1.0,
            "km" => 0.001,
            "mi" => 1.0 / 1609.344,
            other => {
                return Err(LocationError::invalid(format!(
                    "unknown distance unit {other} (use m, km or mi)"
                )));
            }
        };
        let limit = q.limit.unwrap_or(5).clamp(1, 50);
        let classes = q.category.as_deref().map(|c| self.category_classes(c));
        if let Some(c) = &classes
            && c.is_empty()
        {
            return Err(LocationError::invalid(format!(
                "unknown category “{}”; try a term such as pharmacy, cafe, school or supermarket, or an OSM tag like amenity=pharmacy",
                q.category.clone().unwrap_or_default()
            )));
        }
        let kinds: Vec<String> = match (&q.kinds, &classes) {
            (_, Some(_)) => vec!["poi".into()],
            (Some(k), None) => k.clone(),
            (None, None) => vec!["address".into(), "poi".into(), "street".into()],
        };
        let radius =
            q.radius_m.unwrap_or(if classes.is_some() { 2000.0 } else { 250.0 }).clamp(1.0, 50_000.0);
        let inside = self.covers(q.lon, q.lat);
        let admin =
            if inside { self.admin_at(q.lon, q.lat).map_err(LocationError::internal)? } else { vec![] };
        let p = [q.lon, q.lat];
        let dlat = radius / 110_574.0;
        let dlon = radius / (111_320.0 * q.lat.to_radians().cos().max(0.01));
        let ph = kinds.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let mut args: Vec<rusqlite::types::Value> = vec![
            rusqlite::types::Value::Real(q.lon - dlon),
            rusqlite::types::Value::Real(q.lon + dlon),
            rusqlite::types::Value::Real(q.lat - dlat),
            rusqlite::types::Value::Real(q.lat + dlat),
        ];
        args.extend(kinds.iter().map(|k| rusqlite::types::Value::Text(k.clone())));
        let rows = self
            .rows(
                &format!(
                    "SELECT {COLS} FROM entries WHERE id IN (SELECT id FROM entries_rtree WHERE maxx >= ?1 AND minx <= ?2 AND maxy >= ?3 AND miny <= ?4) AND kind IN ({ph})"
                ),
                args,
            )
            .map_err(LocationError::internal)?;
        let mut near: Vec<(f64, Row)> = rows
            .into_iter()
            .filter(|r| classes.as_ref().is_none_or(|c| c.contains(&r.class)))
            .map(|r| {
                let d = if r.kind == "street" {
                    self.geometry(r.id)
                        .map_or_else(|| geodesic_m(p, [r.lon, r.lat]), |g| line_distance_m(p, &g))
                } else {
                    geodesic_m(p, [r.lon, r.lat])
                };
                (d, r)
            })
            .filter(|(d, _)| *d <= radius)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
        let nearest: Vec<Near> = near
            .into_iter()
            .take(limit)
            .map(|(d, r)| {
                let hit = self.hit(&r, "nearest", 1.0, 1.0, None, Some(d));
                Near { distance: ((d * factor) * 1000.0).round() / 1000.0, units: units.clone(), hit }
            })
            .collect();
        let message = if !inside {
            Some(format!(
                "This point is outside the installed search region ({}); nothing can be looked up here offline.",
                self.region
            ))
        } else if nearest.is_empty() {
            Some(format!(
                "Nothing found within {} m. Increase the search distance or change the category.",
                radius.round()
            ))
        } else {
            None
        };
        Ok(ReverseResult {
            lon: q.lon,
            lat: q.lat,
            coverage: self.coverage(Some(inside)),
            admin,
            nearest,
            ranked_by: "straight line".into(),
            radius_m: radius,
            category: classes.map(|c| c.join(",")),
            message,
        })
    }
}
