//! Build the place-search index from a regional OSM extract (decision 0021).
//!
//! One SQLite file per region:
//! * `entries`: places, points of interest, addresses, streets and administrative areas, with
//!   the original spelling, aliases (`alt_name`, `old_name`, `official_name`, `short_name`,
//!   `loc_name`, `name:*`), structured address parts, a representative point, a bounding box,
//!   an importance prior and the OSM identity. Feature IDs use the data set encoding
//!   (node·10+1, way·10+2, relation·10+3) and name the data set layer that holds the same
//!   feature, so a search result can highlight it on the map.
//! * `entries_fts`: FTS5 over normalized name, aliases, address and category text (contentless;
//!   rowid = entry id). Normalization is [`super::normalize::normalize`], the same function the
//!   query side uses.
//! * `entries_rtree`: R-tree over entry bounding boxes (reverse lookup, vicinity).
//! * `geoms`: full administrative polygons and street lines (WKB, EPSG:4326) for exact
//!   point-in-polygon and point-to-street distances.
//! * `categories`: search terms (English and Dutch synonyms) → OSM key=value.
//! * `meta`: schema version, OSM revision and timestamp, region and bounds. The catalogue's
//!   product entry must match these before the index is promoted or opened.

use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result, bail};
use gdal::{
    Dataset, DatasetOptions, GdalOpenFlags,
    vector::{Geometry, LayerAccess},
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use super::normalize::normalize;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct IndexMeta {
    pub region: String,
    /// Search coverage [w, s, e, n].
    pub bbox: [f64; 4],
    pub osm_revision: String,
    pub osm_timestamp: String,
    pub source_sha256: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BuildStats {
    pub places: u64,
    pub pois: u64,
    pub addresses: u64,
    pub streets: u64,
    pub admin: u64,
    pub total: u64,
}

const PLACE_CLASSES: &[&str] = &[
    "city",
    "town",
    "village",
    "suburb",
    "quarter",
    "neighbourhood",
    "hamlet",
    "locality",
    "isolated_dwelling",
];
/// Place classes that the data set's `places` layer holds (same feature IDs).
const DATASET_PLACES: &[&str] = &["city", "town", "village", "suburb", "neighbourhood", "quarter", "hamlet"];
const POI_KEYS: &[&str] =
    &["amenity", "shop", "tourism", "leisure", "historic", "office", "craft", "healthcare"];
/// Data set POI keys (the `pois` layer).
const DATASET_POI_KEYS: &[&str] = &["amenity", "shop", "tourism", "leisure", "historic", "office", "craft"];
const ROAD_CLASSES: &[&str] = &[
    "motorway",
    "motorway_link",
    "trunk",
    "trunk_link",
    "primary",
    "primary_link",
    "secondary",
    "secondary_link",
    "tertiary",
    "tertiary_link",
    "unclassified",
    "residential",
    "living_street",
    "service",
    "pedestrian",
    "footway",
    "cycleway",
    "path",
    "track",
    "steps",
];
const ALIAS_KEYS: &[&str] =
    &["alt_name", "old_name", "official_name", "short_name", "loc_name", "int_name", "reg_name"];
const LANDUSE_NATURAL: &[&str] = &["wood", "grassland", "scrub", "heath", "wetland", "beach", "sand"];
const LEISURE_AREAS: &[&str] = &[
    "park",
    "garden",
    "pitch",
    "playground",
    "sports_centre",
    "golf_course",
    "nature_reserve",
    "common",
    "recreation_ground",
    "stadium",
];

/// Search terms → OSM classes. Terms are normalized on insert.
pub const CATEGORY_TERMS: &[(&str, &str)] = &[
    ("cafe", "amenity=cafe"),
    ("coffee", "amenity=cafe"),
    ("koffie", "amenity=cafe"),
    ("restaurant", "amenity=restaurant"),
    ("eten", "amenity=restaurant"),
    ("fast food", "amenity=fast_food"),
    ("snackbar", "amenity=fast_food"),
    ("bar", "amenity=bar"),
    ("pub", "amenity=pub"),
    ("kroeg", "amenity=pub"),
    ("supermarket", "shop=supermarket"),
    ("supermarkt", "shop=supermarket"),
    ("grocery", "shop=supermarket"),
    ("bakery", "shop=bakery"),
    ("bakker", "shop=bakery"),
    ("pharmacy", "amenity=pharmacy"),
    ("apotheek", "amenity=pharmacy"),
    ("chemist", "shop=chemist"),
    ("drogist", "shop=chemist"),
    ("hospital", "amenity=hospital"),
    ("ziekenhuis", "amenity=hospital"),
    ("doctor", "amenity=doctors"),
    ("doctors", "amenity=doctors"),
    ("huisarts", "amenity=doctors"),
    ("gp", "amenity=doctors"),
    ("dentist", "amenity=dentist"),
    ("tandarts", "amenity=dentist"),
    ("school", "amenity=school"),
    ("university", "amenity=university"),
    ("universiteit", "amenity=university"),
    ("kindergarten", "amenity=kindergarten"),
    ("library", "amenity=library"),
    ("bibliotheek", "amenity=library"),
    ("bank", "amenity=bank"),
    ("atm", "amenity=atm"),
    ("pinautomaat", "amenity=atm"),
    ("geldautomaat", "amenity=atm"),
    ("post office", "amenity=post_office"),
    ("postkantoor", "amenity=post_office"),
    ("police", "amenity=police"),
    ("politie", "amenity=police"),
    ("fire station", "amenity=fire_station"),
    ("brandweer", "amenity=fire_station"),
    ("parking", "amenity=parking"),
    ("parkeren", "amenity=parking"),
    ("bicycle parking", "amenity=bicycle_parking"),
    ("fietsenstalling", "amenity=bicycle_parking"),
    ("fuel", "amenity=fuel"),
    ("petrol", "amenity=fuel"),
    ("gas station", "amenity=fuel"),
    ("tankstation", "amenity=fuel"),
    ("charging", "amenity=charging_station"),
    ("laadpaal", "amenity=charging_station"),
    ("museum", "tourism=museum"),
    ("hotel", "tourism=hotel"),
    ("hostel", "tourism=hostel"),
    ("attraction", "tourism=attraction"),
    ("viewpoint", "tourism=viewpoint"),
    ("church", "amenity=place_of_worship"),
    ("kerk", "amenity=place_of_worship"),
    ("place of worship", "amenity=place_of_worship"),
    ("cinema", "amenity=cinema"),
    ("bioscoop", "amenity=cinema"),
    ("theatre", "amenity=theatre"),
    ("theater", "amenity=theatre"),
    ("park", "leisure=park"),
    ("playground", "leisure=playground"),
    ("speeltuin", "leisure=playground"),
    ("sports centre", "leisure=sports_centre"),
    ("swimming pool", "leisure=swimming_pool"),
    ("zwembad", "leisure=swimming_pool"),
    ("station", "railway=station"),
    ("train station", "railway=station"),
    ("treinstation", "railway=station"),
    ("toilet", "amenity=toilets"),
    ("toilets", "amenity=toilets"),
    ("wc", "amenity=toilets"),
    ("clothes", "shop=clothes"),
    ("kleding", "shop=clothes"),
    ("bicycle shop", "shop=bicycle"),
    ("fietsenwinkel", "shop=bicycle"),
    ("hairdresser", "shop=hairdresser"),
    ("kapper", "shop=hairdresser"),
];

/// Readable label for an OSM class (`amenity=fast_food` → `Fast food`).
pub fn category_label(class: &str) -> String {
    let v = class.split_once('=').map_or(class, |(_, v)| v);
    let known = match class {
        "amenity=cafe" => Some("Café"),
        "amenity=doctors" => Some("Doctor"),
        "amenity=place_of_worship" => Some("Place of worship"),
        "amenity=toilets" => Some("Toilets"),
        "railway=station" | "public_transport=station" => Some("Station"),
        "shop=clothes" => Some("Clothes shop"),
        "shop=bicycle" => Some("Bicycle shop"),
        _ => None,
    };
    if let Some(k) = known {
        return k.into();
    }
    let s = v.replace('_', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

pub fn place_label(class: &str) -> &'static str {
    match class {
        "city" => "City",
        "town" => "Town",
        "village" => "Village",
        "suburb" => "Suburb",
        "quarter" => "Quarter",
        "neighbourhood" => "Neighbourhood",
        "hamlet" => "Hamlet",
        "locality" => "Locality",
        _ => "Place",
    }
}

pub fn admin_label(level: i64) -> &'static str {
    match level {
        2 => "Country",
        3 => "Region",
        4 => "Province",
        5 | 6 => "District",
        7 => "Area",
        8 => "Municipality",
        9 => "District (wijk)",
        10 => "Neighbourhood (buurt)",
        _ => "Administrative area",
    }
}

#[derive(Debug, Clone, Default)]
struct Entry {
    kind: &'static str,
    class: String,
    name: String,
    aliases: Vec<(String, String)>,
    street: Option<String>,
    housenumber: Option<String>,
    postcode: Option<String>,
    city: Option<String>,
    lon: f64,
    lat: f64,
    bbox: [f64; 4],
    importance: f64,
    osm_type: &'static str,
    osm_id: i64,
    feature_id: i64,
    layer: Option<&'static str>,
    admin_level: Option<i64>,
    wkb: Option<Vec<u8>>,
}

type Tags = HashMap<String, String>;

fn parse_hstore(s: &str, out: &mut Tags) {
    // "k"=>"v","k2"=>"v2" with backslash escapes
    let b = s.as_bytes();
    let mut i = 0;
    let read = |i: &mut usize| -> Option<String> {
        while *i < b.len() && b[*i] != b'"' {
            *i += 1;
        }
        *i += 1;
        let mut v = Vec::new();
        while *i < b.len() {
            match b[*i] {
                b'\\' if *i + 1 < b.len() => {
                    v.push(b[*i + 1]);
                    *i += 2;
                }
                b'"' => {
                    *i += 1;
                    return String::from_utf8(v).ok();
                }
                c => {
                    v.push(c);
                    *i += 1;
                }
            }
        }
        None
    };
    while i < b.len() {
        let Some(k) = read(&mut i) else { break };
        let Some(v) = read(&mut i) else { break };
        out.insert(k, v);
    }
}

fn tags_of(f: &gdal::vector::Feature, names: &[String]) -> Tags {
    let mut t = Tags::new();
    for (i, n) in names.iter().enumerate() {
        if matches!(n.as_str(), "osm_id" | "osm_way_id" | "z_order") {
            continue;
        }
        let Ok(Some(v)) = f.field_as_string(i) else { continue };
        if n == "other_tags" {
            parse_hstore(&v, &mut t);
        } else if !v.is_empty() {
            t.insert(n.clone(), v);
        }
    }
    t
}

fn id_field(f: &gdal::vector::Feature, names: &[String], name: &str) -> Option<i64> {
    let i = names.iter().position(|n| n == name)?;
    f.field_as_string(i).ok().flatten()?.parse().ok()
}

fn aliases(t: &Tags, name: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let n0 = normalize(name);
    let mut push = |k: &str, v: &str| {
        for part in v.split(';') {
            let p = part.trim();
            if !p.is_empty() && normalize(p) != n0 && !out.iter().any(|(_, x)| normalize(x) == normalize(p)) {
                out.push((k.to_string(), p.to_string()));
            }
        }
    };
    for k in ALIAS_KEYS {
        if let Some(v) = t.get(*k) {
            push(k, v);
        }
    }
    let mut lang: Vec<(&String, &String)> = t.iter().filter(|(k, _)| k.starts_with("name:")).collect();
    lang.sort();
    for (k, v) in lang {
        push(k, v);
    }
    out
}

fn bbox_of(g: &Geometry) -> [f64; 4] {
    let e = g.envelope();
    [e.MinX, e.MinY, e.MaxX, e.MaxY]
}

fn point_of(g: &Geometry) -> Option<(f64, f64)> {
    let p = if g.geometry_type() == gdal_sys::OGRwkbGeometryType::wkbPoint {
        Some(g.clone())
    } else {
        // GEOS refuses some invalid (self-touching) multipolygons: fall back to the centroid,
        // then to the bounding-box centre.
        crate::geom::point_on_surface(g).ok().or_else(|| crate::geom::centroid(g).ok())
    };
    if let Some(p) = p.filter(|p| !p.is_empty()) {
        let (x, y, _) = p.get_point(0);
        if x.is_finite() && y.is_finite() {
            return Some((x, y));
        }
    }
    let b = bbox_of(g);
    (b[0].is_finite() && b[1].is_finite()).then_some(((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0))
}

fn inside(b: &[f64; 4], lon: f64, lat: f64) -> bool {
    lon >= b[0] && lon <= b[2] && lat >= b[1] && lat <= b[3]
}

fn road_rank(class: &str) -> f64 {
    match class {
        "motorway" | "trunk" | "primary" => 0.6,
        "secondary" | "tertiary" => 0.57,
        "residential" | "living_street" | "unclassified" | "pedestrian" => 0.55,
        "service" | "track" => 0.4,
        _ => 0.42,
    }
}

fn place_importance(class: &str) -> f64 {
    match class {
        "city" => 1.0,
        "town" => 0.92,
        "village" => 0.82,
        "suburb" => 0.75,
        "quarter" => 0.68,
        "neighbourhood" => 0.62,
        "hamlet" => 0.55,
        _ => 0.45,
    }
}

fn admin_importance(level: i64) -> f64 {
    match level {
        2 => 1.0,
        3 | 4 => 0.95,
        5..=8 => 0.9,
        9 => 0.72,
        _ => 0.62,
    }
}

fn poi_class(t: &Tags) -> Option<(String, &'static str)> {
    for k in POI_KEYS {
        if let Some(v) = t.get(*k) {
            return Some((format!("{k}={v}"), k));
        }
    }
    if t.get("railway").map(String::as_str) == Some("station") {
        return Some(("railway=station".into(), "railway"));
    }
    if t.get("public_transport").map(String::as_str) == Some("station") {
        return Some(("public_transport=station".into(), "public_transport"));
    }
    None
}

fn address_entry(
    t: &Tags,
    lon: f64,
    lat: f64,
    bbox: [f64; 4],
    osm: (&'static str, i64, i64),
    layer: Option<&'static str>,
) -> Option<Entry> {
    let hn = t.get("addr:housenumber")?;
    let street = t.get("addr:street").or_else(|| t.get("addr:place"))?;
    Some(Entry {
        kind: "address",
        class: "address".into(),
        name: format!("{street} {hn}"),
        street: Some(street.clone()),
        housenumber: Some(hn.clone()),
        postcode: t.get("addr:postcode").cloned(),
        city: t.get("addr:city").cloned(),
        lon,
        lat,
        bbox,
        importance: 0.5,
        osm_type: osm.0,
        osm_id: osm.1,
        feature_id: osm.2,
        layer,
        ..Default::default()
    })
}

struct Segment {
    name: String,
    norm: String,
    class: String,
    fid: i64,
    osm_id: i64,
    bbox: [f64; 4],
    coords: Vec<(f64, f64)>,
    length: f64,
}

/// Group named road segments into streets: same normalized name and touching (within ~60 m).
fn streets(mut segs: Vec<Segment>) -> Vec<Entry> {
    segs.sort_by(|a, b| a.norm.cmp(&b.norm).then(a.fid.cmp(&b.fid)));
    let mut out = Vec::new();
    let mut i = 0;
    while i < segs.len() {
        let mut j = i;
        while j < segs.len() && segs[j].norm == segs[i].norm {
            j += 1;
        }
        let group = &segs[i..j];
        // union-find on expanded bbox overlap
        let n = group.len();
        let mut parent: Vec<usize> = (0..n).collect();
        fn find(p: &mut [usize], x: usize) -> usize {
            let mut r = x;
            while p[r] != r {
                r = p[r];
            }
            let mut y = x;
            while p[y] != r {
                let nx = p[y];
                p[y] = r;
                y = nx;
            }
            r
        }
        let grow = 0.0009; // ≈ 60 m in latitude
        for a in 0..n {
            for b in a + 1..n {
                let (p, q) = (group[a].bbox, group[b].bbox);
                if p[0] - grow <= q[2] && q[0] - grow <= p[2] && p[1] - grow <= q[3] && q[1] - grow <= p[3] {
                    let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                    if ra != rb {
                        parent[ra] = rb;
                    }
                }
            }
        }
        let mut clusters: HashMap<usize, Vec<usize>> = HashMap::new();
        for k in 0..n {
            let r = find(&mut parent, k);
            clusters.entry(r).or_default().push(k);
        }
        let mut keys: Vec<usize> = clusters.keys().copied().collect();
        keys.sort_by_key(|k| clusters[k].iter().map(|x| group[*x].fid).min());
        for key in keys {
            let members = &clusters[&key];
            let mut bbox = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
            let mut names: HashMap<&str, f64> = HashMap::new();
            let mut best_class = ("", 0.0);
            let mut longest = members[0];
            for &m in members {
                let s = &group[m];
                bbox = [
                    bbox[0].min(s.bbox[0]),
                    bbox[1].min(s.bbox[1]),
                    bbox[2].max(s.bbox[2]),
                    bbox[3].max(s.bbox[3]),
                ];
                *names.entry(s.name.as_str()).or_default() += s.length;
                let r = road_rank(&s.class);
                if r > best_class.1 {
                    best_class = (s.class.as_str(), r);
                }
                if s.length > group[longest].length {
                    longest = m;
                }
            }
            let name = names
                .iter()
                .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)))
                .map(|(n, _)| n.to_string())
                .unwrap_or_default();
            // Representative point: the vertex of the longest segment nearest its middle.
            let s = &group[longest];
            let (lon, lat) = s.coords[s.coords.len() / 2];
            let lines: Vec<&[(f64, f64)]> = members.iter().map(|m| group[*m].coords.as_slice()).collect();
            out.push(Entry {
                wkb: Some(multiline_wkb(&lines)),
                kind: "street",
                class: best_class.0.to_string(),
                name,
                lon,
                lat,
                bbox,
                importance: best_class.1,
                osm_type: "way",
                osm_id: s.osm_id,
                feature_id: s.fid,
                layer: Some("osm.roads"),
                ..Default::default()
            });
        }
        i = j;
    }
    out
}

/// ISO WKB MultiLineString (little endian, 2D).
fn multiline_wkb(lines: &[&[(f64, f64)]]) -> Vec<u8> {
    let mut w = vec![1u8];
    w.extend(5u32.to_le_bytes());
    w.extend((lines.len() as u32).to_le_bytes());
    for l in lines {
        w.push(1);
        w.extend(2u32.to_le_bytes());
        w.extend((l.len() as u32).to_le_bytes());
        for (x, y) in l.iter() {
            w.extend(x.to_le_bytes());
            w.extend(y.to_le_bytes());
        }
    }
    w
}

fn approx_len(c: &[(f64, f64)]) -> f64 {
    c.windows(2)
        .map(|w| {
            let lat = ((w[0].1 + w[1].1) / 2.0).to_radians();
            ((w[1].0 - w[0].0) * 111_320.0 * lat.cos()).hypot((w[1].1 - w[0].1) * 110_574.0)
        })
        .sum()
}

fn layer_names(l: &gdal::vector::Layer) -> Vec<String> {
    l.defn().fields().map(|f| f.name()).collect()
}

fn point_feature(f: &gdal::vector::Feature, names: &[String], bbox: &[f64; 4], out: &mut Vec<Entry>) {
    let Some(g) = f.geometry() else { return };
    let Some((lon, lat)) = point_of(g) else { return };
    if !inside(bbox, lon, lat) {
        return;
    }
    let t = tags_of(f, names);
    let Some(osm) = id_field(f, names, "osm_id") else { return };
    let fid = osm * 10 + 1;
    let b = [lon, lat, lon, lat];
    let name = t.get("name").cloned();
    if let (Some(n), Some(p)) = (&name, t.get("place"))
        && PLACE_CLASSES.contains(&p.as_str())
    {
        out.push(Entry {
            kind: "place",
            class: p.clone(),
            name: n.clone(),
            aliases: aliases(&t, n),
            lon,
            lat,
            bbox: b,
            importance: place_importance(p),
            osm_type: "node",
            osm_id: osm,
            feature_id: fid,
            layer: DATASET_PLACES.contains(&p.as_str()).then_some("osm.places"),
            ..Default::default()
        });
    } else if let (Some(n), Some((class, key))) = (&name, poi_class(&t)) {
        out.push(Entry {
            kind: "poi",
            class,
            name: n.clone(),
            aliases: aliases(&t, n),
            street: t.get("addr:street").cloned(),
            housenumber: t.get("addr:housenumber").cloned(),
            postcode: t.get("addr:postcode").cloned(),
            city: t.get("addr:city").cloned(),
            lon,
            lat,
            bbox: b,
            importance: if key == "railway" || key == "public_transport" {
                0.62
            } else if key == "tourism" {
                0.52
            } else {
                0.47
            },
            osm_type: "node",
            osm_id: osm,
            feature_id: fid,
            layer: DATASET_POI_KEYS.contains(&key).then_some("osm.pois"),
            ..Default::default()
        });
    }
    if let Some(a) = address_entry(&t, lon, lat, b, ("node", osm, fid), None) {
        out.push(a);
    }
}

fn line_feature(f: &gdal::vector::Feature, names: &[String], bbox: &[f64; 4], segs: &mut Vec<Segment>) {
    let Some(g) = f.geometry() else { return };
    let t = tags_of(f, names);
    let (Some(name), Some(hw)) = (t.get("name"), t.get("highway")) else { return };
    if !ROAD_CLASSES.contains(&hw.as_str()) {
        return;
    }
    let Some(osm) = id_field(f, names, "osm_id") else { return };
    let coords: Vec<(f64, f64)> = (0..g.point_count())
        .map(|i| {
            let (x, y, _) = g.get_point(i as i32);
            (x, y)
        })
        .collect();
    if coords.is_empty() || !coords.iter().any(|(x, y)| inside(bbox, *x, *y)) {
        return;
    }
    segs.push(Segment {
        name: name.clone(),
        norm: normalize(name),
        class: hw.clone(),
        fid: osm * 10 + 2,
        osm_id: osm,
        bbox: bbox_of(g),
        length: approx_len(&coords),
        coords,
    });
}

fn area_feature(f: &gdal::vector::Feature, names: &[String], bbox: &[f64; 4], out: &mut Vec<Entry>) {
    let Some(g) = f.geometry() else { return };
    let t = tags_of(f, names);
    let (osm_type, osm, fid) = match id_field(f, names, "osm_way_id") {
        Some(w) => ("way", w, w * 10 + 2),
        None => match id_field(f, names, "osm_id") {
            Some(r) => ("relation", r, r * 10 + 3),
            None => return,
        },
    };
    let b = bbox_of(g);
    let intersects = b[0] <= bbox[2] && b[2] >= bbox[0] && b[1] <= bbox[3] && b[3] >= bbox[1];
    if !intersects {
        return;
    }
    let name = t.get("name").cloned();
    let level = t.get("admin_level").and_then(|v| v.parse::<i64>().ok());
    if t.get("boundary").map(String::as_str) == Some("administrative")
        && let (Some(n), Some(lv)) = (&name, level)
        && (2..=10).contains(&lv)
    {
        let Some((lon, lat)) = point_of(g) else { return };
        out.push(Entry {
            kind: "admin",
            class: format!("admin_level={lv}"),
            name: n.clone(),
            aliases: aliases(&t, n),
            postcode: None,
            lon,
            lat,
            bbox: b,
            importance: admin_importance(lv),
            osm_type,
            osm_id: osm,
            feature_id: fid,
            layer: (8..=10).contains(&lv).then_some("osm.boundaries"),
            admin_level: Some(lv),
            wkb: g.wkb().ok(),
            ..Default::default()
        });
        return;
    }
    let Some((lon, lat)) = point_of(g) else { return };
    if !inside(bbox, lon, lat) {
        return;
    }
    let building = t.get("building").is_some_and(|v| v != "no");
    let water = t.get("natural").map(String::as_str) == Some("water")
        || t.contains_key("water")
        || t.get("waterway").map(String::as_str) == Some("riverbank")
        || matches!(t.get("landuse").map(String::as_str), Some("reservoir") | Some("basin"));
    let landuse = t.contains_key("landuse")
        || t.get("leisure").is_some_and(|v| LEISURE_AREAS.contains(&v.as_str()))
        || t.get("natural").is_some_and(|v| LANDUSE_NATURAL.contains(&v.as_str()));
    // Same precedence as the data set build: the layer that holds this feature.
    let layer = if building {
        Some("osm.buildings")
    } else if water {
        Some("osm.water")
    } else if landuse {
        Some("osm.landuse")
    } else {
        None
    };
    if let (Some(n), Some(p)) = (&name, t.get("place"))
        && PLACE_CLASSES.contains(&p.as_str())
    {
        out.push(Entry {
            kind: "place",
            class: p.clone(),
            name: n.clone(),
            aliases: aliases(&t, n),
            lon,
            lat,
            bbox: b,
            importance: place_importance(p) - 0.02,
            osm_type,
            osm_id: osm,
            feature_id: fid,
            layer,
            ..Default::default()
        });
    } else if let (Some(n), Some((class, key))) = (&name, poi_class(&t)) {
        let poi_layer = layer.or(DATASET_POI_KEYS.contains(&key).then_some("osm.pois"));
        out.push(Entry {
            kind: "poi",
            class,
            name: n.clone(),
            aliases: aliases(&t, n),
            street: t.get("addr:street").cloned(),
            housenumber: t.get("addr:housenumber").cloned(),
            postcode: t.get("addr:postcode").cloned(),
            city: t.get("addr:city").cloned(),
            lon,
            lat,
            bbox: b,
            importance: if key == "railway" || key == "public_transport" {
                0.62
            } else if key == "tourism" {
                0.52
            } else {
                0.47
            },
            osm_type,
            osm_id: osm,
            feature_id: fid,
            layer: poi_layer,
            ..Default::default()
        });
    }
    if let Some(a) = address_entry(
        &t,
        lon,
        lat,
        b,
        (osm_type, osm, fid),
        if building { Some("osm.buildings") } else { layer },
    ) {
        out.push(a);
    }
}

/// Read every entry from an OSM extract. Points inside `bbox` only; administrative areas that
/// intersect it.
fn read_entries(pbf: &Path, bbox: [f64; 4]) -> Result<Vec<Entry>> {
    let ds = Dataset::open_ex(
        pbf,
        DatasetOptions {
            open_flags: GdalOpenFlags::GDAL_OF_VECTOR | GdalOpenFlags::GDAL_OF_READONLY,
            open_options: Some(&["INTERLEAVED_READING=YES"]),
            ..Default::default()
        },
    )
    .with_context(|| format!("open {}", pbf.display()))?;
    // Dataset-level reading (GDALDatasetGetNextFeature) visits every layer of the OSM driver in
    // one pass; per-layer iteration resets the reader and loses the later layers.
    let mut layers: Vec<(String, Vec<String>, gdal::vector::Defn)> = Vec::new();
    for name in ["points", "lines", "multipolygons"] {
        let l = ds.layer_by_name(name)?;
        layers.push((name.to_string(), layer_names(&l), gdal::vector::Defn::from_layer(&l)));
    }
    let mut out = Vec::new();
    let mut segs = Vec::new();
    loop {
        let mut hl: gdal_sys::OGRLayerH = std::ptr::null_mut();
        // SAFETY: valid dataset handle; the returned feature (or NULL at the end) is owned by us
        // and released by `Feature`'s Drop (or OGR_F_Destroy for skipped layers).
        let hf = unsafe {
            gdal_sys::GDALDatasetGetNextFeature(
                ds.c_dataset(),
                &mut hl,
                std::ptr::null_mut(),
                None,
                std::ptr::null_mut(),
            )
        };
        if hf.is_null() {
            break;
        }
        // SAFETY: the belonging layer handle is valid while the dataset is open.
        let lname =
            unsafe { std::ffi::CStr::from_ptr(gdal_sys::OGR_L_GetName(hl)) }.to_string_lossy().into_owned();
        let Some((_, names, defn)) = layers.iter().find(|l| l.0 == lname) else {
            // SAFETY: owned feature handle from GDALDatasetGetNextFeature.
            unsafe { gdal_sys::OGR_F_Destroy(hf) };
            continue;
        };
        // SAFETY: owned feature handle of a layer with this definition.
        let f = unsafe { gdal::vector::Feature::from_c_feature(defn, hf) };
        match lname.as_str() {
            "points" => point_feature(&f, names, &bbox, &mut out),
            "lines" => line_feature(&f, names, &bbox, &mut segs),
            _ => area_feature(&f, names, &bbox, &mut out),
        }
    }
    out.extend(streets(segs));
    Ok(out)
}

/// Fill `city` from the smallest municipality-level area (admin level 8, else 7..4) containing
/// the entry, when the entry has no `addr:city`.
fn assign_cities(entries: &mut [Entry]) {
    let mut areas: Vec<(i64, String, Geometry, [f64; 4])> = entries
        .iter()
        .filter(|e| e.kind == "admin" && e.admin_level.is_some_and(|l| (4..=8).contains(&l)))
        .filter_map(|e| {
            Some((e.admin_level?, e.name.clone(), Geometry::from_wkb(e.wkb.as_ref()?).ok()?, e.bbox))
        })
        .collect();
    areas.sort_by_key(|a| std::cmp::Reverse(a.0)); // most local first
    for e in entries.iter_mut() {
        if e.city.is_some() || e.kind == "admin" {
            continue;
        }
        for (_, name, g, b) in &areas {
            if !inside(b, e.lon, e.lat) {
                continue;
            }
            let Ok(p) = Geometry::from_wkt(&format!("POINT({} {})", e.lon, e.lat)) else { continue };
            if g.contains(&p) {
                e.city = Some(name.clone());
                break;
            }
        }
    }
}

fn address_text(e: &Entry) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for v in [&e.street, &e.housenumber, &e.postcode, &e.city].into_iter().flatten() {
        parts.push(v);
    }
    let mut s = normalize(&parts.join(" "));
    if let Some(pc) = &e.postcode {
        // also the joined form "2611hd"
        s.push(' ');
        s.push_str(&normalize(pc).replace(' ', ""));
    }
    if let Some(hn) = &e.housenumber {
        let joined = normalize(hn).replace(' ', "");
        s.push(' ');
        s.push_str(&joined);
    }
    s
}

fn category_text(e: &Entry) -> String {
    match e.kind {
        "poi" => {
            let v = e.class.split_once('=').map_or(e.class.as_str(), |(_, v)| v);
            let terms: Vec<&str> =
                CATEGORY_TERMS.iter().filter(|(_, c)| *c == e.class).map(|(t, _)| *t).collect();
            normalize(&format!("{} {} {}", category_label(&e.class), v.replace('_', " "), terms.join(" ")))
        }
        "place" => normalize(place_label(&e.class)),
        "admin" => normalize(&format!("{} gemeente", admin_label(e.admin_level.unwrap_or(0)))),
        "street" => "street straat".into(),
        _ => "address adres".into(),
    }
}

fn compact_entry_rows(db: &Connection) -> Result<()> {
    const DICTIONARY_COLUMNS: [&str; 8] =
        ["kind", "class", "street", "postcode", "city", "importance", "osm_type", "layer"];
    let mut encode = String::new();
    let mut decode = String::new();
    for column in DICTIONARY_COLUMNS {
        let table = format!("entry_{column}");
        db.execute_batch(&format!(
            "CREATE TABLE {table}(id INTEGER PRIMARY KEY, value UNIQUE);
             INSERT INTO {table}(value) SELECT {column} FROM entry_values WHERE {column} IS NOT NULL
                 GROUP BY {column} ORDER BY count(*) DESC, {column};"
        ))?;
        encode.push_str(&format!(" LEFT JOIN {table} ON {table}.value = e.{column}"));
        decode.push_str(&format!(" LEFT JOIN {table} ON {table}.id = e.{column}"));
    }
    let feature_id = |osm_type| {
        format!(
            "e.osm_id * 10 + CASE coalesce({osm_type}, 'node') WHEN 'node' THEN 1 WHEN 'way' THEN 2 WHEN 'relation' THEN 3 END"
        )
    };
    let original_id = feature_id("e.osm_type");
    let restored_id = feature_id("entry_osm_type.value");
    db.execute_batch(&format!(
        "CREATE TABLE entry_rows(
            id INTEGER PRIMARY KEY, kind INTEGER NOT NULL, class INTEGER, name TEXT,
            aliases TEXT, street INTEGER, housenumber TEXT, postcode INTEGER, city INTEGER,
            lon REAL NOT NULL, lat REAL NOT NULL, minx REAL, miny REAL,
            maxx REAL, maxy REAL, importance INTEGER NOT NULL,
            osm_type INTEGER, osm_id INTEGER NOT NULL, feature_id INTEGER,
            layer INTEGER, admin_level INTEGER);
         INSERT INTO entry_rows SELECT e.id, entry_kind.id, entry_class.id, e.name, e.aliases,
            entry_street.id, e.housenumber, entry_postcode.id, entry_city.id, e.lon, e.lat,
            e.minx, e.miny, e.maxx, e.maxy, entry_importance.id, entry_osm_type.id,
            e.osm_id, nullif(e.feature_id, {original_id}), entry_layer.id, e.admin_level
            FROM entry_values e {encode} ORDER BY e.id;
         DROP TABLE entry_values;
         CREATE VIEW entries AS SELECT e.id, entry_kind.value AS kind,
            coalesce(entry_class.value, entry_kind.value) AS class,
            coalesce(e.name, entry_street.value || ' ' || e.housenumber) AS name,
            coalesce(e.aliases, '[]') AS aliases, entry_street.value AS street,
            e.housenumber, entry_postcode.value AS postcode, entry_city.value AS city, e.lon, e.lat,
            coalesce(e.minx, e.lon) AS minx, coalesce(e.miny, e.lat) AS miny,
            coalesce(e.maxx, e.lon) AS maxx, coalesce(e.maxy, e.lat) AS maxy,
            entry_importance.value AS importance, coalesce(entry_osm_type.value, 'node') AS osm_type,
            e.osm_id, coalesce(e.feature_id, {restored_id}) AS feature_id,
            entry_layer.value AS layer, e.admin_level FROM entry_rows e {decode};"
    ))?;
    Ok(())
}

/// Build the index at `out` (replaced). Returns entry counts.
pub fn build(pbf: &Path, out: &Path, meta: &IndexMeta) -> Result<BuildStats> {
    let mut entries = read_entries(pbf, meta.bbox)?;
    if entries.is_empty() {
        bail!("no searchable entries in {}", pbf.display());
    }
    assign_cities(&mut entries);
    // Deterministic order: kind, normalized name, OSM id.
    entries.sort_by(|a, b| {
        a.kind
            .cmp(b.kind)
            .then_with(|| normalize(&a.name).cmp(&normalize(&b.name)))
            .then(a.feature_id.cmp(&b.feature_id))
    });
    let tmp = out.with_extension("sqlite.part");
    let _ = std::fs::remove_file(&tmp);
    let mut db = Connection::open(&tmp)?;
    // Keep repeated values in lookup tables and expose the original row values through `entries`.
    // Index single-character prefixes for house numbers.
    db.execute_batch(
        "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA page_size=4096;
         CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TEMP TABLE entry_values(
            id INTEGER PRIMARY KEY, kind TEXT NOT NULL, class TEXT, name TEXT,
            aliases TEXT, street TEXT, housenumber TEXT, postcode TEXT, city TEXT,
            lon REAL NOT NULL, lat REAL NOT NULL, minx REAL, miny REAL,
            maxx REAL, maxy REAL, importance REAL NOT NULL,
            osm_type TEXT, osm_id INTEGER NOT NULL, feature_id INTEGER NOT NULL,
            layer TEXT, admin_level INTEGER);
         CREATE VIRTUAL TABLE entries_fts USING fts5(name, aliases, address, category, content='',
            tokenize='unicode61 remove_diacritics 0', prefix='1');
         CREATE VIRTUAL TABLE entries_rtree USING rtree(id, minx, maxx, miny, maxy);
         CREATE TABLE geoms(id INTEGER PRIMARY KEY, wkb BLOB NOT NULL);
         CREATE TABLE categories(term TEXT NOT NULL, class TEXT NOT NULL, label TEXT NOT NULL, PRIMARY KEY(term, class));",
    )?;
    let mut stats = BuildStats::default();
    {
        let tx = db.transaction()?;
        {
            let mut ins = tx.prepare(
                "INSERT INTO entry_values VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)",
            )?;
            let mut fts = tx.prepare(
                "INSERT INTO entries_fts(rowid, name, aliases, address, category) VALUES (?1,?2,?3,?4,?5)",
            )?;
            let mut rt = tx.prepare("INSERT INTO entries_rtree VALUES (?1,?2,?3,?4,?5)")?;
            let mut adm = tx.prepare("INSERT INTO geoms VALUES (?1,?2)")?;
            for (i, e) in entries.iter().enumerate() {
                let id = i as i64 + 1;
                let aliases = if e.aliases.is_empty() {
                    None
                } else {
                    let aliases: Vec<_> =
                        e.aliases.iter().map(|(k, v)| serde_json::json!({"key": k, "value": v})).collect();
                    Some(serde_json::to_string(&aliases)?)
                };
                let address_name = e.kind == "address"
                    && e.street.as_deref().zip(e.housenumber.as_deref()).is_some_and(|(street, house)| {
                        e.name.strip_prefix(street).and_then(|rest| rest.strip_prefix(' ')) == Some(house)
                    });
                ins.execute(params![
                    id,
                    e.kind,
                    (e.class != e.kind).then_some(e.class.as_str()),
                    (!address_name).then_some(e.name.as_str()),
                    aliases,
                    e.street,
                    e.housenumber,
                    e.postcode,
                    e.city,
                    e.lon,
                    e.lat,
                    (e.bbox[0] != e.lon).then_some(e.bbox[0]),
                    (e.bbox[1] != e.lat).then_some(e.bbox[1]),
                    (e.bbox[2] != e.lon).then_some(e.bbox[2]),
                    (e.bbox[3] != e.lat).then_some(e.bbox[3]),
                    e.importance,
                    (e.osm_type != "node").then_some(e.osm_type),
                    e.osm_id,
                    e.feature_id,
                    e.layer,
                    e.admin_level
                ])?;
                let alias_text = e.aliases.iter().map(|(_, v)| normalize(v)).collect::<Vec<_>>().join(" ");
                let addr = if e.kind == "street" {
                    normalize(e.city.as_deref().unwrap_or(""))
                } else {
                    address_text(e)
                };
                fts.execute(params![id, normalize(&e.name), alias_text, addr, category_text(e)])?;
                rt.execute(params![id, e.bbox[0], e.bbox[2], e.bbox[1], e.bbox[3]])?;
                if let Some(w) = &e.wkb {
                    adm.execute(params![id, w])?;
                }
                match e.kind {
                    "place" => stats.places += 1,
                    "poi" => stats.pois += 1,
                    "address" => stats.addresses += 1,
                    "street" => stats.streets += 1,
                    _ => stats.admin += 1,
                }
            }
            let mut cat = tx.prepare("INSERT OR IGNORE INTO categories VALUES (?1,?2,?3)")?;
            for (term, class) in CATEGORY_TERMS {
                cat.execute(params![normalize(term), class, category_label(class)])?;
            }
            let mut m = tx.prepare("INSERT INTO meta VALUES (?1,?2)")?;
            stats.total = entries.len() as u64;
            for (k, v) in [
                ("schema_version", SCHEMA_VERSION.to_string()),
                ("region", meta.region.clone()),
                ("bbox", serde_json::to_string(&meta.bbox)?),
                ("osm_revision", meta.osm_revision.clone()),
                ("osm_timestamp", meta.osm_timestamp.clone()),
                ("source_sha256", meta.source_sha256.clone()),
                ("normalizer", "nfkd-strip-marks-lower/1".into()),
                ("entries", stats.total.to_string()),
            ] {
                m.execute(params![k, v])?;
            }
        }
        compact_entry_rows(&tx)?;
        tx.commit()?;
    }
    db.execute_batch("INSERT INTO entries_fts(entries_fts) VALUES('optimize'); VACUUM;")?;
    drop(db);
    std::fs::rename(&tmp, out)?;
    Ok(stats)
}

/// Read the `meta` table of an index.
pub fn read_meta(path: &Path) -> Result<HashMap<String, String>> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut st = db.prepare("SELECT key, value FROM meta")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hstore_and_labels() {
        let mut t = Tags::new();
        parse_hstore(r#""addr:street"=>"Oude Delft","name:en"=>"Old \"Church\"""#, &mut t);
        assert_eq!(t["addr:street"], "Oude Delft");
        assert_eq!(t["name:en"], "Old \"Church\"");
        assert_eq!(category_label("amenity=fast_food"), "Fast food");
        assert_eq!(category_label("amenity=cafe"), "Café");
        let al = aliases(&t, "Oude Kerk");
        assert_eq!(al, vec![("name:en".to_string(), "Old \"Church\"".to_string())]);
    }
}
