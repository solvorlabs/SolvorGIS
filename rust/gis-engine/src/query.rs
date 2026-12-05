//! Exact, index-assisted spatial selection and feature lookup.
//!
//! Render hit-testing in the viewer only *preselects* features. The authoritative answer
//! comes from here: the GeoPackage R-tree narrows candidates by envelope, then GEOS decides
//! the predicate exactly. `dwithin` measures in metres in the local UTM zone of the query.
//! Results are feature IDs (== vector tile feature IDs), never native handles.

use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    Dataset,
    cpl::CslStringList,
    spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef},
    vector::{Geometry, LayerAccess},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Predicate {
    /// Feature shares any point with the query geometry.
    Intersects,
    /// Feature lies entirely inside the query polygon (containment).
    Within,
    /// Feature lies within `distanceM` metres of the query geometry.
    Dwithin,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureQuery {
    pub dataset_logical_id: String,
    pub geometry: Value,
    pub predicate: Predicate,
    #[serde(default)]
    pub distance_m: Option<f64>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResult {
    pub dataset_logical_id: String,
    /// Matching feature IDs, ascending.
    pub ids: Vec<i64>,
    pub truncated: bool,
    /// Envelope candidates returned by the spatial index before the exact test.
    pub candidates: usize,
    pub millis: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FeatureRecord {
    pub id: i64,
    pub properties: Map<String, Value>,
    /// [west, south, east, north] of the feature geometry in EPSG:4326.
    pub bbox: Option<[f64; 4]>,
}

pub const DEFAULT_LIMIT: usize = 10_000;
pub const MAX_LIMIT: usize = 100_000;
pub const MAX_FEATURES_PER_LOOKUP: usize = 1_000;

thread_local! {
    static OPEN: RefCell<HashMap<PathBuf, Dataset>> = RefCell::new(HashMap::new());
}

/// Close this thread's cached dataset handles (needed before replacing files on Windows).
pub fn close_all() {
    OPEN.with(|open| open.borrow_mut().clear());
}

/// Run `f` with a per-thread cached read-only dataset handle.
pub(crate) fn with_dataset<T>(path: &Path, f: impl FnOnce(&Dataset) -> Result<T>) -> Result<T> {
    OPEN.with(|open| {
        let mut open = open.borrow_mut();
        if let Some(ds) = open.get(path) {
            return f(ds);
        }
        let ds = Dataset::open(path).with_context(|| format!("open {}", path.display()))?;
        f(open.entry(path.to_path_buf()).or_insert(ds))
    })
}

/// A selection reads FIDs and geometry only. Keep attribute decoding enabled for later lookups
/// on the same cached layer.
fn without_attributes<T>(
    layer: &mut gdal::vector::Layer<'_>,
    scan: impl FnOnce(&mut gdal::vector::Layer<'_>) -> Result<T>,
) -> Result<T> {
    let mut ignored = CslStringList::new();
    for field in layer.defn().fields() {
        let name = field.name();
        if !name.eq_ignore_ascii_case("OGR_GEOMETRY") && !name.eq_ignore_ascii_case("OGR_STYLE") {
            ignored.add_string(&name)?;
        }
    }
    // SAFETY: the layer stays live for the scan. GDAL processes the list during this call.
    let raw = unsafe { layer.c_layer() };
    unsafe { gdal_sys::OGR_L_SetIgnoredFields(raw, ignored.as_ptr().cast()) };
    let result = scan(layer);
    layer.clear_spatial_filter();
    // SAFETY: this same layer is still live. A null list restores all fields.
    unsafe { gdal_sys::OGR_L_SetIgnoredFields(raw, std::ptr::null_mut()) };
    result
}

fn wgs84() -> Result<SpatialRef> {
    let mut s = SpatialRef::from_epsg(4326)?;
    s.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    Ok(s)
}

fn utm_for(lon: f64, lat: f64) -> Result<SpatialRef> {
    let zone = (((lon + 180.0) / 6.0).floor() as i32).clamp(0, 59) + 1;
    let epsg = if lat >= 0.0 { 32600 + zone } else { 32700 + zone };
    let mut s = SpatialRef::from_epsg(epsg as u32)?;
    s.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    Ok(s)
}

fn parse_geometry(v: &Value) -> Result<Geometry> {
    let t = v.get("type").and_then(Value::as_str).unwrap_or_default();
    if !matches!(t, "Point" | "LineString" | "Polygon") {
        bail!("query geometry must be a GeoJSON Point, LineString or Polygon");
    }
    let g = Geometry::from_geojson(&v.to_string()).context("invalid GeoJSON geometry")?;
    if g.is_empty() {
        bail!("query geometry is empty");
    }
    // Freehand lassos self-intersect; repair rather than reject.
    if !g.is_valid() {
        return g.make_valid(&CslStringList::new()).context("could not repair query geometry");
    }
    Ok(g)
}

/// Run an exact query against `layer` of the GeoPackage at `gpkg`.
pub fn query(gpkg: &Path, layer_name: &str, q: &FeatureQuery) -> Result<QueryResult> {
    let t0 = Instant::now();
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let geom = parse_geometry(&q.geometry)?;
    if q.predicate == Predicate::Within && !matches!(q.geometry["type"].as_str(), Some("Polygon")) {
        bail!("'within' needs a polygon query geometry");
    }
    let env = geom.envelope();
    let (cx, cy) = ((env.MinX + env.MaxX) / 2.0, (env.MinY + env.MaxY) / 2.0);

    with_dataset(gpkg, |ds| {
        let mut layer = ds.layer_by_name(layer_name).map_err(|_| anyhow!("layer {layer_name} not found"))?;
        let mut ids = Vec::new();
        let mut candidates = 0usize;
        without_attributes(&mut layer, |layer| {
            match q.predicate {
                Predicate::Intersects | Predicate::Within => {
                    layer.set_spatial_filter_rect(env.MinX, env.MinY, env.MaxX, env.MaxY);
                    let prepared = crate::geometry::Prepared::new(&geom);
                    for f in layer.features() {
                        candidates += 1;
                        let Some(fg) = f.geometry() else { continue };
                        let hit = match q.predicate {
                            Predicate::Intersects => prepared.intersects(fg),
                            _ => prepared.contains(fg),
                        };
                        if hit && let Some(fid) = f.fid() {
                            ids.push(fid as i64);
                        }
                    }
                }
                Predicate::Dwithin => {
                    let d = q.distance_m.ok_or_else(|| anyhow!("dwithin needs distanceM"))?;
                    if !(0.0..=50_000.0).contains(&d) {
                        bail!("distanceM must be between 0 and 50000");
                    }
                    // Envelope expanded by d in degrees (generous at this latitude), then exact metres.
                    let dlat = d / 110_574.0 * 1.01;
                    let dlon = d / (111_320.0 * cy.to_radians().cos().max(0.01)) * 1.01;
                    layer.set_spatial_filter_rect(
                        env.MinX - dlon,
                        env.MinY - dlat,
                        env.MaxX + dlon,
                        env.MaxY + dlat,
                    );
                    let to_utm = CoordTransform::new(&wgs84()?, &utm_for(cx, cy)?)?;
                    let qg = geom.transform(&to_utm)?;
                    for f in layer.features() {
                        candidates += 1;
                        let Some(fg) = f.geometry() else { continue };
                        let fu = fg.transform(&to_utm)?;
                        // SAFETY: both geometry handles are valid for the duration of the call.
                        let dist = unsafe { gdal_sys::OGR_G_Distance(fu.c_geometry(), qg.c_geometry()) };
                        if dist >= 0.0
                            && dist <= d
                            && let Some(fid) = f.fid()
                        {
                            ids.push(fid as i64);
                        }
                    }
                }
            }
            Ok(())
        })?;
        ids.sort_unstable();
        ids.dedup();
        let truncated = ids.len() > limit;
        ids.truncate(limit);
        Ok(QueryResult {
            dataset_logical_id: q.dataset_logical_id.clone(),
            ids,
            truncated,
            candidates,
            millis: t0.elapsed().as_secs_f64() * 1000.0,
        })
    })
}

/// Attributes (and bbox) for up to `MAX_FEATURES_PER_LOOKUP` feature IDs, in request order.
pub fn features(gpkg: &Path, layer_name: &str, ids: &[i64]) -> Result<Vec<FeatureRecord>> {
    if ids.len() > MAX_FEATURES_PER_LOOKUP {
        bail!("at most {MAX_FEATURES_PER_LOOKUP} features per lookup");
    }
    with_dataset(gpkg, |ds| {
        let layer = ds.layer_by_name(layer_name).map_err(|_| anyhow!("layer {layer_name} not found"))?;
        let names: Vec<String> = layer.defn().fields().map(|f| f.name()).collect();
        let mut out = Vec::with_capacity(ids.len());
        for &id in ids {
            if id < 0 {
                continue;
            }
            let Some(f) = layer.feature(id as u64) else { continue };
            let mut props = Map::new();
            for idx in 0..f.field_count() {
                // SAFETY: valid feature handle and in-range field index.
                let set = unsafe { gdal_sys::OGR_F_IsFieldSetAndNotNull(f.c_feature(), idx as i32) } != 0;
                if !set {
                    continue;
                }
                let name = names.get(idx).cloned().unwrap_or_default();
                let v = match f.field(idx)? {
                    Some(gdal::vector::FieldValue::IntegerValue(i)) => json!(i),
                    Some(gdal::vector::FieldValue::Integer64Value(i)) => json!(i),
                    Some(gdal::vector::FieldValue::RealValue(r)) => json!(r),
                    Some(gdal::vector::FieldValue::StringValue(s)) => json!(s),
                    Some(other) => json!(format!("{other:?}")),
                    None => continue,
                };
                props.insert(name, v);
            }
            let bbox = f.geometry().map(|g| {
                let e = g.envelope();
                [e.MinX, e.MinY, e.MaxX, e.MaxY]
            });
            out.push(FeatureRecord { id, properties: props, bbox });
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdal::{DriverManager, vector::LayerOptions};

    /// 10×10 grid of 0.001° squares (0.0008° wide, gaps between) plus one point per cell centre.
    /// Square at column c, row r has FID 1000 + r*10 + c; its point has FID 2000 + r*10 + c.
    fn grid() -> std::path::PathBuf {
        static ONCE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        ONCE.get_or_init(make_grid).clone()
    }

    fn make_grid() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("solvor-query-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("grid.gpkg");
        let _ = std::fs::remove_file(&path);
        let drv = DriverManager::get_driver_by_name("GPKG").unwrap();
        let mut ds = drv.create_vector_only(&path).unwrap();
        let srs = SpatialRef::from_epsg(4326).unwrap();
        for (name, gt) in [
            ("squares", gdal_sys::OGRwkbGeometryType::wkbPolygon),
            ("points", gdal_sys::OGRwkbGeometryType::wkbPoint),
        ] {
            let layer =
                ds.create_layer(LayerOptions { name, srs: Some(&srs), ty: gt, options: None }).unwrap();
            layer.create_defn_fields(&[("label", gdal::vector::OGRFieldType::OFTString)]).unwrap();
            for r in 0..10 {
                for c in 0..10 {
                    let (x, y) = (4.0 + c as f64 * 0.001, 52.0 + r as f64 * 0.001);
                    let (fid, wkt) = if name == "squares" {
                        (
                            1000 + r * 10 + c,
                            format!(
                                "POLYGON(({x} {y},{} {y},{} {},{x} {},{x} {y}))",
                                x + 0.0008,
                                x + 0.0008,
                                y + 0.0008,
                                y + 0.0008
                            ),
                        )
                    } else {
                        (2000 + r * 10 + c, format!("POINT({} {})", x + 0.0004, y + 0.0004))
                    };
                    let defn = layer.defn();
                    let mut f = gdal::vector::Feature::new(defn).unwrap();
                    f.set_geometry(Geometry::from_wkt(&wkt).unwrap()).unwrap();
                    f.set_field_string(0, name).unwrap();
                    // SAFETY: valid feature handle.
                    unsafe { gdal_sys::OGR_F_SetFID(f.c_feature(), fid) };
                    f.create(&layer).unwrap();
                }
            }
        }
        path
    }

    fn q(pred: Predicate, geom: Value, d: Option<f64>) -> FeatureQuery {
        FeatureQuery {
            dataset_logical_id: "t".into(),
            geometry: geom,
            predicate: pred,
            distance_m: d,
            limit: None,
        }
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Value {
        json!({"type": "Polygon", "coordinates": [[[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]]})
    }

    #[test]
    fn intersects_and_within_match_hand_computed_oracle() {
        let g = grid();
        // Box covering cells c=1..3 fully and cutting into c=4 (x 4.0010..4.0042), rows r=2..3 fully.
        let b = rect(4.0010, 52.0020, 4.0042, 52.0038);
        let inter = query(&g, "squares", &q(Predicate::Intersects, b.clone(), None)).unwrap();
        let expect_inter: Vec<i64> =
            [2, 3].iter().flat_map(|r| (1..=4).map(move |c| 1000 + r * 10 + c)).collect();
        assert_eq!(inter.ids, expect_inter);
        let within = query(&g, "squares", &q(Predicate::Within, b, None)).unwrap();
        let expect_within: Vec<i64> =
            [2, 3].iter().flat_map(|r| (1..=3).map(move |c| 1000 + r * 10 + c)).collect();
        assert_eq!(within.ids, expect_within);
        assert!(inter.candidates >= inter.ids.len());
        let records = features(&g, "squares", &within.ids[..1]).unwrap();
        assert_eq!(records[0].properties["label"], "squares");
    }

    #[test]
    fn freehand_self_intersecting_lasso_is_repaired() {
        let g = grid();
        // Bow-tie crossing itself at (4.0009, 52.0004): make_valid splits it into a left lobe
        // holding the centre of cell (0,0) and a right lobe holding cell (1,0); the centre of
        // cell (0,1) at y=52.0014 lies above both lobes (top edge y=52.0013).
        let bowtie = json!({"type": "Polygon", "coordinates": [[[3.9995, 51.9995], [4.0023, 52.0013], [4.0023, 51.9995], [3.9995, 52.0013], [3.9995, 51.9995]]]});
        let r = query(&g, "points", &q(Predicate::Intersects, bowtie, None)).unwrap();
        assert_eq!(r.ids, vec![2000, 2001]);
    }

    #[test]
    fn dwithin_uses_metres() {
        let g = grid();
        // Point at the centre of cell (5,5); neighbours' centres are 0.001° away:
        // ~68.7 m east-west and ~111.3 m north-south at 52°N.
        let p = json!({"type": "Point", "coordinates": [4.0054, 52.0054]});
        let near = query(&g, "points", &q(Predicate::Dwithin, p.clone(), Some(80.0))).unwrap();
        assert_eq!(near.ids, vec![2054, 2055, 2056]);
        let far = query(&g, "points", &q(Predicate::Dwithin, p, Some(120.0))).unwrap();
        assert_eq!(far.ids, vec![2045, 2054, 2055, 2056, 2065]);
    }

    #[test]
    fn feature_lookup_returns_bbox_and_respects_order() {
        let g = grid();
        let f = features(&g, "squares", &[1011, 1000, 999_999]).unwrap();
        assert_eq!(f.iter().map(|r| r.id).collect::<Vec<_>>(), vec![1011, 1000]);
        let b = f[0].bbox.unwrap();
        assert!((b[0] - 4.001).abs() < 1e-9 && (b[1] - 52.001).abs() < 1e-9);
    }

    #[test]
    fn rejects_bad_requests() {
        let g = grid();
        assert!(
            query(
                &g,
                "squares",
                &q(Predicate::Within, json!({"type": "Point", "coordinates": [4.0, 52.0]}), None)
            )
            .is_err()
        );
        assert!(
            query(
                &g,
                "squares",
                &q(Predicate::Dwithin, json!({"type": "Point", "coordinates": [4.0, 52.0]}), None)
            )
            .is_err()
        );
        assert!(query(&g, "nope", &q(Predicate::Intersects, rect(4.0, 52.0, 4.1, 52.1), None)).is_err());
    }
}
