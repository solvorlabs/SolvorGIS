//! Features of a layer for statistics, charts and print: a user dataset in the project's store
//! (GeoPackage on the desktop, PostGIS hosted) or a public data-set layer (GeoPackage file).
//! Geometries are handed out in EPSG:4326; rows come in feature-id order.

use std::path::PathBuf;

use anyhow::{Context, Result};
use gdal::{
    Dataset,
    spatial_ref::{AxisMappingStrategy, SpatialRef},
    vector::{Geometry, LayerAccess},
};
use serde_json::{Map, Value};

use crate::{crs::Transformer, model::DatasetRecord, query, store::FeatureStore};

pub enum Source<'a> {
    Store(&'a dyn FeatureStore, &'a DatasetRecord),
    File { path: PathBuf, layer: String },
}

/// Callback: (fid, properties, geometry in EPSG:4326 when asked for) → continue?
pub type Visit<'f> = dyn FnMut(i64, &Map<String, Value>, Option<&Geometry>) -> Result<bool> + 'f;

impl Source<'_> {
    /// Visit rows intersecting `bbox` ([w, s, e, n] in EPSG:4326) in fid order.
    pub fn scan(&self, bbox: Option<[f64; 4]>, with_geom: bool, f: &mut Visit) -> Result<()> {
        match self {
            Source::Store(store, rec) => {
                let to = query::to_wgs84(rec)?;
                let native = match (bbox, query::from_wgs84(rec, bbox)?) {
                    (Some(b), Some(t)) => Some(t.bbox(b)?),
                    (b, _) => b,
                };
                query::scan(*store, rec, None, native, |feat| {
                    let g = if with_geom {
                        match &feat.wkb {
                            Some(w) => {
                                let w = match &to {
                                    Some(t) => t.wkb(w)?,
                                    None => w.clone(),
                                };
                                Some(Geometry::from_wkb(&w)?)
                            }
                            None => None,
                        }
                    } else {
                        None
                    };
                    f(feat.fid, &feat.props, g.as_ref())
                })
            }
            Source::File { path, layer } => {
                let ds = Dataset::open(path).with_context(|| format!("open {}", path.display()))?;
                let mut l = ds.layer_by_name(layer)?;
                let to = match l.spatial_ref() {
                    Some(s) => {
                        let wgs = SpatialRef::from_epsg(4326)?;
                        if s.auth_code().ok() == Some(4326) || s == wgs {
                            None
                        } else {
                            let def = s.to_wkt()?;
                            Some(Transformer::new(&def, "EPSG:4326", None)?)
                        }
                    }
                    None => None,
                };
                if let Some(b) = bbox {
                    match &to {
                        None => l.set_spatial_filter_rect(b[0], b[1], b[2], b[3]),
                        Some(_) => {
                            let back = Transformer::new(
                                "EPSG:4326",
                                &l.spatial_ref().map(|s| s.to_wkt()).transpose()?.unwrap_or_default(),
                                Some(b),
                            )?;
                            let nb = back.bbox(b)?;
                            l.set_spatial_filter_rect(nb[0], nb[1], nb[2], nb[3]);
                        }
                    }
                }
                let names: Vec<String> = l.defn().fields().map(|fd| fd.name()).collect();
                let mut rows: Vec<(i64, Map<String, Value>, Option<Geometry>)> = Vec::new();
                for feat in l.features() {
                    let fid = feat.fid().map(|x| x as i64).unwrap_or(0);
                    let mut props = Map::new();
                    for (i, n) in names.iter().enumerate() {
                        let v = match feat.field(i)? {
                            None => Value::Null,
                            Some(gdal::vector::FieldValue::IntegerValue(x)) => Value::from(x),
                            Some(gdal::vector::FieldValue::Integer64Value(x)) => Value::from(x),
                            Some(gdal::vector::FieldValue::RealValue(x)) => {
                                serde_json::Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null)
                            }
                            Some(gdal::vector::FieldValue::StringValue(s)) => Value::String(s),
                            Some(other) => Value::String(format!("{other:?}")),
                        };
                        props.insert(n.clone(), v);
                    }
                    let g = if with_geom {
                        match feat.geometry() {
                            Some(g) => Some(match &to {
                                Some(t) => Geometry::from_wkb(&t.wkb(&crate::import::iso_wkb(g)?)?)?,
                                None => {
                                    let mut c = g.clone();
                                    if let Some(mut s) = c.spatial_ref() {
                                        s.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
                                    }
                                    c.set_spatial_ref(SpatialRef::from_epsg(4326)?);
                                    c
                                }
                            }),
                            None => None,
                        }
                    } else {
                        None
                    };
                    rows.push((fid, props, g));
                }
                rows.sort_by_key(|r| r.0);
                for (fid, props, g) in rows {
                    if !f(fid, &props, g.as_ref())? {
                        break;
                    }
                }
                Ok(())
            }
        }
    }
}
