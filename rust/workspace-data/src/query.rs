//! Reading user datasets: attribute-table pages, exact selection and GeoJSON for display.
//!
//! Filters are expressions (`expr.rs`) compiled to the store's SQL dialect. Spatial predicates
//! are exact and evaluated in Rust on the full-resolution geometry after an envelope prefilter,
//! so both stores return identical IDs for identical requests.

use anyhow::{Result, anyhow, bail};
use gdal::vector::Geometry;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    crs::{Transformer, crs_definition},
    expr, geom,
    model::{DatasetKind, DatasetRecord, Feature},
    store::{Cursor, FeatureStore, PageRequest},
};

pub const MAX_SELECTION: usize = 100_000;
pub const MAX_GEOJSON: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpatialPredicate {
    Intersects,
    Within,
    Dwithin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpatialFilter {
    /// GeoJSON geometry in EPSG:4326.
    pub geometry: Value,
    pub predicate: SpatialPredicate,
    #[serde(default)]
    pub distance_m: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectRequest {
    /// Attribute filter in the expression language.
    #[serde(default)]
    pub filter: Option<String>,
    #[serde(default)]
    pub spatial: Option<SpatialFilter>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectResult {
    pub ids: Vec<i64>,
    pub truncated: bool,
    pub candidates: usize,
    pub revision: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRequest {
    #[serde(default)]
    pub filter: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub desc: bool,
    #[serde(default)]
    pub after: Option<Cursor>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub fids: Option<Vec<i64>>,
    /// Include each row's geometry (GeoJSON, EPSG:4326) — used by the editor.
    #[serde(default)]
    pub geometry: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRow {
    pub fid: i64,
    pub properties: Map<String, Value>,
    pub geometry_type: Option<String>,
    /// [w, s, e, n] in EPSG:4326.
    pub bbox: Option<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TablePage {
    pub rows: Vec<TableRow>,
    pub next: Option<Cursor>,
    pub total: Option<i64>,
    pub revision: i64,
}

pub fn filter_sql(
    store: &dyn FeatureStore,
    rec: &DatasetRecord,
    filter: Option<&str>,
) -> Result<Option<String>> {
    match filter.map(str::trim).filter(|f| !f.is_empty()) {
        None => Ok(None),
        Some(f) => {
            let e = expr::parse_checked(f, &rec.fields)?;
            Ok(Some(expr::to_sql(&e, store.dialect(), &rec.fields)?))
        }
    }
}

pub(crate) fn to_wgs84(rec: &DatasetRecord) -> Result<Option<Transformer>> {
    if rec.epsg == Some(4326) {
        return Ok(None);
    }
    Ok(Some(Transformer::new(&crs_definition(rec), "EPSG:4326", rec.bbox)?))
}

pub(crate) fn from_wgs84(rec: &DatasetRecord, aoi: Option<[f64; 4]>) -> Result<Option<Transformer>> {
    if rec.epsg == Some(4326) {
        return Ok(None);
    }
    Ok(Some(Transformer::new("EPSG:4326", &crs_definition(rec), aoi.or(rec.bbox))?))
}

pub fn table(store: &dyn FeatureStore, rec: &DatasetRecord, req: &TableRequest) -> Result<TablePage> {
    if rec.kind != DatasetKind::Vector {
        bail!("rasters have no attribute table");
    }
    let t = to_wgs84(rec)?;
    let page = store.page(
        rec,
        &PageRequest {
            filter_sql: filter_sql(store, rec, req.filter.as_deref())?,
            sort: req.sort.clone(),
            desc: req.desc,
            after: req.after.clone(),
            limit: req.limit.unwrap_or(100).clamp(1, 1000),
            bbox: None,
            fids: req.fids.clone(),
            with_total: true,
        },
    )?;
    let mut rows = Vec::with_capacity(page.rows.len());
    for f in page.rows {
        let (gt, bbox, geometry) = match f.wkb.as_deref().map(Geometry::from_wkb) {
            Some(Ok(g)) => {
                let e = g.envelope();
                let b = match &t {
                    Some(t) => t.bbox([e.MinX, e.MinY, e.MaxX, e.MaxY]).ok(),
                    None => Some([e.MinX, e.MinY, e.MaxX, e.MaxY]),
                };
                let geom = if req.geometry {
                    let w = match &t {
                        Some(t) => t.wkb(f.wkb.as_deref().unwrap_or_default())?,
                        None => f.wkb.clone().unwrap_or_default(),
                    };
                    Some(serde_json::from_str::<Value>(&Geometry::from_wkb(&w)?.json()?)?)
                } else {
                    None
                };
                (Some(g.geometry_name()), b, geom)
            }
            _ => (None, None, None),
        };
        rows.push(TableRow { fid: f.fid, properties: f.props, geometry_type: gt, bbox, geometry });
    }
    Ok(TablePage { rows, next: page.next, total: page.total, revision: rec.revision })
}

/// Iterate all rows matching a filter/bbox in fid order, in batches.
pub fn scan(
    store: &dyn FeatureStore,
    rec: &DatasetRecord,
    filter: Option<String>,
    bbox: Option<[f64; 4]>,
    mut f: impl FnMut(Feature) -> Result<bool>,
) -> Result<()> {
    let mut after = None;
    loop {
        let page = store.page(
            rec,
            &PageRequest {
                filter_sql: filter.clone(),
                after: after.clone(),
                limit: 2000,
                bbox,
                ..Default::default()
            },
        )?;
        let n = page.rows.len();
        for row in page.rows {
            if !f(row)? {
                return Ok(());
            }
        }
        match page.next {
            Some(c) if n > 0 => after = Some(c),
            _ => return Ok(()),
        }
    }
}

fn utm_epsg(lon: f64, lat: f64) -> String {
    let zone = (((lon + 180.0) / 6.0).floor() as i32).clamp(0, 59) + 1;
    format!("EPSG:{}", if lat >= 0.0 { 32600 + zone } else { 32700 + zone })
}

/// Exact selection: attribute filter (SQL) + spatial predicate (Rust/GEOS).
pub fn select(store: &dyn FeatureStore, rec: &DatasetRecord, req: &SelectRequest) -> Result<SelectResult> {
    if rec.kind != DatasetKind::Vector {
        bail!("rasters cannot be selected");
    }
    let limit = req.limit.unwrap_or(10_000).clamp(1, MAX_SELECTION);
    let fsql = filter_sql(store, rec, req.filter.as_deref())?;
    let mut ids = Vec::new();
    let mut candidates = 0usize;
    let mut truncated = false;
    match &req.spatial {
        None => scan(store, rec, fsql, None, |f| {
            candidates += 1;
            if ids.len() >= limit {
                truncated = true;
                return Ok(false);
            }
            ids.push(f.fid);
            Ok(true)
        })?,
        Some(sp) => {
            let q4326 = geom::from_geojson(&sp.geometry)?;
            let q4326 = if q4326.is_valid() { q4326 } else { geom::repair(&q4326)? };
            if sp.predicate == SpatialPredicate::Within && geom::dim(&q4326) != 2 {
                bail!("'within' needs an area (polygon) to test against");
            }
            let e = q4326.envelope();
            let (cx, cy) = ((e.MinX + e.MaxX) / 2.0, (e.MinY + e.MaxY) / 2.0);
            match sp.predicate {
                SpatialPredicate::Intersects | SpatialPredicate::Within => {
                    let aoi = [e.MinX, e.MinY, e.MaxX, e.MaxY];
                    let t = from_wgs84(rec, Some(aoi))?;
                    let q = match &t {
                        Some(t) => Geometry::from_wkb(&t.wkb(&crate::import::iso_wkb(&q4326)?)?)?,
                        None => q4326.clone(),
                    };
                    let qe = q.envelope();
                    scan(store, rec, fsql, Some([qe.MinX, qe.MinY, qe.MaxX, qe.MaxY]), |f| {
                        candidates += 1;
                        let Some(w) = &f.wkb else { return Ok(true) };
                        let g = Geometry::from_wkb(w)?;
                        let hit = if sp.predicate == SpatialPredicate::Intersects {
                            g.intersects(&q)
                        } else {
                            g.within(&q)
                        };
                        if hit {
                            if ids.len() >= limit {
                                truncated = true;
                                return Ok(false);
                            }
                            ids.push(f.fid);
                        }
                        Ok(true)
                    })?;
                }
                SpatialPredicate::Dwithin => {
                    let d = sp
                        .distance_m
                        .filter(|d| d.is_finite() && *d >= 0.0)
                        .ok_or_else(|| anyhow!("distance must be a non-negative number of metres"))?;
                    if d > 100_000.0 {
                        bail!("distance is limited to 100 km");
                    }
                    let utm = utm_epsg(cx, cy);
                    let to_utm_q = Transformer::new("EPSG:4326", &utm, None)?;
                    let q = Geometry::from_wkb(&to_utm_q.wkb(&crate::import::iso_wkb(&q4326)?)?)?;
                    let to_utm_f = Transformer::new(&crs_definition(rec), &utm, None)?;
                    // Envelope prefilter in the dataset CRS: the query box grown by d (in degrees as an upper bound).
                    let grow = d / 111_000.0 * 1.5;
                    let aoi = [
                        e.MinX - grow / cy.to_radians().cos().max(0.1),
                        e.MinY - grow,
                        e.MaxX + grow / cy.to_radians().cos().max(0.1),
                        e.MaxY + grow,
                    ];
                    let bbox = match from_wgs84(rec, Some(aoi))? {
                        Some(t) => t.bbox(aoi)?,
                        None => aoi,
                    };
                    scan(store, rec, fsql, Some(bbox), |f| {
                        candidates += 1;
                        let Some(w) = &f.wkb else { return Ok(true) };
                        let g = Geometry::from_wkb(&to_utm_f.wkb(w)?)?;
                        if geom::distance(&g, &q) <= d {
                            if ids.len() >= limit {
                                truncated = true;
                                return Ok(false);
                            }
                            ids.push(f.fid);
                        }
                        Ok(true)
                    })?;
                }
            }
        }
    }
    ids.sort_unstable();
    Ok(SelectResult { ids, truncated, candidates, revision: rec.revision })
}

/// GeoJSON FeatureCollection (EPSG:4326) for display, optionally within a bbox ([w,s,e,n]).
pub fn geojson(
    store: &dyn FeatureStore,
    rec: &DatasetRecord,
    bbox: Option<[f64; 4]>,
    filter: Option<&str>,
) -> Result<Value> {
    if rec.kind != DatasetKind::Vector {
        bail!("rasters are served as tiles");
    }
    let t = to_wgs84(rec)?;
    let native_bbox = match (bbox, from_wgs84(rec, bbox)?) {
        (Some(b), Some(t)) => Some(t.bbox(b)?),
        (Some(b), None) => Some(b),
        _ => None,
    };
    let mut feats = Vec::new();
    let mut truncated = false;
    scan(store, rec, filter_sql(store, rec, filter)?, native_bbox, |f| {
        if feats.len() >= MAX_GEOJSON {
            truncated = true;
            return Ok(false);
        }
        let geometry = match &f.wkb {
            Some(w) => {
                let w4326 = match &t {
                    Some(t) => t.wkb(w)?,
                    None => w.clone(),
                };
                let g = Geometry::from_wkb(&w4326)?;
                serde_json::from_str::<Value>(&g.json()?)?
            }
            None => Value::Null,
        };
        feats.push(json!({"type": "Feature", "id": f.fid, "properties": f.props, "geometry": geometry}));
        Ok(true)
    })?;
    Ok(
        json!({"type": "FeatureCollection", "features": feats, "revision": rec.revision, "truncated": truncated}),
    )
}

/// Full features by fid (dataset CRS WKB), in the requested order.
pub fn features(store: &dyn FeatureStore, rec: &DatasetRecord, fids: &[i64]) -> Result<Vec<Feature>> {
    if fids.is_empty() {
        return Ok(vec![]);
    }
    if fids.len() > MAX_SELECTION {
        bail!("too many features requested");
    }
    let mut out = Vec::with_capacity(fids.len());
    for chunk in fids.chunks(1000) {
        let page = store.page(
            rec,
            &PageRequest { fids: Some(chunk.to_vec()), limit: chunk.len(), ..Default::default() },
        )?;
        out.extend(page.rows);
    }
    let order: std::collections::HashMap<i64, usize> =
        fids.iter().enumerate().map(|(i, f)| (*f, i)).collect();
    out.sort_by_key(|f| order.get(&f.fid).copied().unwrap_or(usize::MAX));
    Ok(out)
}
