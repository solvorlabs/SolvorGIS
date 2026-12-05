//! Features of a layer for statistics, charts and print: a user dataset in the project's store
//! (GeoPackage on the desktop, PostGIS hosted) or a public data-set layer (GeoPackage file).
//! Geometries are handed out in EPSG:4326; rows come in feature-id order.

use std::{collections::HashSet, ffi::CStr, path::PathBuf};

use anyhow::{Context, Result};
use gdal::{
    Dataset,
    cpl::CslStringList,
    spatial_ref::SpatialRef,
    vector::{Feature, FieldValue, Geometry, Layer, LayerAccess, LayerCaps, sql::Dialect},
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
        self.scan_fields(bbox, with_geom, None, f)
    }

    /// Limit property decoding in file-backed layers to the fields a caller actually reads.
    pub fn scan_fields(
        &self,
        bbox: Option<[f64; 4]>,
        with_geom: bool,
        fields: Option<&HashSet<&str>>,
        f: &mut Visit,
    ) -> Result<()> {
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
                if (!with_geom || bbox.is_some())
                    && ds.driver().short_name() == "GPKG"
                    && scan_ordered_geopackage(&ds, &l, bbox, with_geom, fields, f)?
                {
                    return Ok(());
                }
                let wgs = (with_geom || bbox.is_some()).then(|| SpatialRef::from_epsg(4326)).transpose()?;
                let to = match (with_geom || bbox.is_some()).then(|| l.spatial_ref()).flatten() {
                    Some(s) => {
                        if s.auth_code().ok() == Some(4326) || wgs.as_ref() == Some(&s) {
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
                let mut names = Vec::new();
                let mut ignored = CslStringList::new();
                for (i, fd) in l.defn().fields().enumerate() {
                    let name = fd.name();
                    if fields.is_none_or(|wanted| wanted.contains(name.as_str())) {
                        names.push((i, name));
                    } else if !name.eq_ignore_ascii_case("OGR_GEOMETRY")
                        && !name.eq_ignore_ascii_case("OGR_STYLE")
                        && fields.is_some_and(|wanted| !wanted.iter().any(|f| f.eq_ignore_ascii_case(&name)))
                    {
                        ignored.add_string(&name)?;
                    }
                }
                if !with_geom
                    && bbox.is_none()
                    && !names.iter().any(|(_, name)| name.eq_ignore_ascii_case("OGR_GEOMETRY"))
                {
                    ignored.add_string("OGR_GEOMETRY")?;
                }
                if !ignored.is_empty() {
                    // SAFETY: GDAL reads the list during this call. This layer and dataset belong to this scan.
                    unsafe { gdal_sys::OGR_L_SetIgnoredFields(l.c_layer(), ignored.as_ptr().cast()) };
                }
                let mut rows: Vec<(i64, Map<String, Value>, Option<Geometry>)> = Vec::new();
                for feat in l.features() {
                    let fid = feat.fid().map(|x| x as i64).unwrap_or(0);
                    let mut props = Map::new();
                    for (i, n) in &names {
                        props.insert(n.clone(), field_value(&feat, *i)?);
                    }
                    let g = if with_geom {
                        match feat.geometry() {
                            Some(g) => Some(match &to {
                                Some(t) => Geometry::from_wkb(&t.wkb(&crate::import::iso_wkb(g)?)?)?,
                                None => {
                                    let mut c = g.clone();
                                    if let Some(wgs) = &wgs {
                                        c.set_spatial_ref(wgs.clone());
                                    }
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

fn field_value(feature: &Feature<'_>, index: usize) -> Result<Value> {
    Ok(match feature.field(index)? {
        None => Value::Null,
        Some(FieldValue::IntegerValue(x)) => Value::from(x),
        Some(FieldValue::Integer64Value(x)) => Value::from(x),
        Some(FieldValue::RealValue(x)) => {
            serde_json::Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null)
        }
        Some(FieldValue::StringValue(s)) => Value::String(s),
        Some(other) => Value::String(format!("{other:?}")),
    })
}

/// Read attributes in primary-key order and use the spatial index for bounded WGS84 layers.
/// The result layer applies the same spatial filter as the ordinary scan.
fn scan_ordered_geopackage(
    ds: &Dataset,
    layer: &Layer<'_>,
    bbox: Option<[f64; 4]>,
    with_geom: bool,
    wanted: Option<&HashSet<&str>>,
    visit: &mut Visit,
) -> Result<bool> {
    // SAFETY: the live layer owns the returned name. Copy it into the query before opening the result set.
    let raw = unsafe { gdal_sys::OGR_L_GetFIDColumn(layer.c_layer()) };
    if raw.is_null() {
        return Ok(false);
    }
    let fid = unsafe { CStr::from_ptr(raw) }.to_str().unwrap_or_default();
    if fid.is_empty() {
        return Ok(false);
    }
    let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let fid = quote(fid);
    let layer_name = layer.name();
    let table = quote(&layer_name);
    let (geometry, filter, wgs) = if let Some([w, s, e, n]) = bbox {
        if ![w, s, e, n].iter().all(|v| v.is_finite())
            || w > e
            || s > n
            || !layer.has_capability(LayerCaps::OLCFastSpatialFilter)
            || layer.spatial_ref().and_then(|srs| srs.auth_code().ok()) != Some(4326)
        {
            return Ok(false);
        }
        let mut geometries = layer.defn().geom_fields();
        let Some(geom) = geometries.next() else {
            return Ok(false);
        };
        let geom_name = geom.name();
        if geom_name.is_empty() || geometries.next().is_some() {
            return Ok(false);
        }
        // GDAL maps negative FIDs to zero in this interface. Keep the ordinary stable sort
        // for ties, whose order can depend on how the driver traverses the spatial index.
        let negative = format!("SELECT {fid} FROM {table} WHERE {fid} < 0 LIMIT 1");
        let Ok(Some(mut check)) = ds.execute_sql(negative, None, Dialect::DEFAULT) else {
            return Ok(false);
        };
        if check.features().next().is_some() {
            return Ok(false);
        }
        let index = quote(&format!("rtree_{layer_name}_{geom_name}"));
        (
            Some(quote(&geom_name)),
            format!(
                " WHERE {fid} IN (SELECT id FROM {index} WHERE maxx >= {w} AND minx <= {e} AND maxy >= {s} AND miny <= {n})"
            ),
            with_geom.then(|| SpatialRef::from_epsg(4326)).transpose()?,
        )
    } else {
        (None, String::new(), None)
    };
    let fields: Vec<_> = layer
        .defn()
        .fields()
        .map(|field| (field.name(), field.field_type()))
        .filter(|(name, _)| wanted.is_none_or(|set| set.contains(name.as_str())))
        .collect();
    let columns = std::iter::once(fid.clone())
        .chain(geometry)
        .chain(fields.iter().map(|(name, _)| quote(name)))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("SELECT {columns} FROM {table}{filter} ORDER BY {fid}");
    let Ok(Some(mut rows)) = ds.execute_sql(sql, None, Dialect::DEFAULT) else {
        return Ok(false);
    };
    if !rows.defn().fields().map(|f| (f.name(), f.field_type())).eq(fields.iter().cloned()) {
        return Ok(false);
    }
    if let Some([w, s, e, n]) = bbox {
        if rows.defn().geom_fields().count() != 1 {
            return Ok(false);
        }
        rows.set_spatial_filter_rect(w, s, e, n);
    }
    let mut props: Map<String, Value> = fields.iter().map(|(name, _)| (name.clone(), Value::Null)).collect();
    for feature in rows.features() {
        for (i, (name, _)) in fields.iter().enumerate() {
            *props.get_mut(name).expect("projected field") = field_value(&feature, i)?;
        }
        let geometry = wgs.as_ref().and_then(|crs| {
            let mut geometry = feature.geometry()?.clone();
            geometry.set_spatial_ref(crs.clone());
            Some(geometry)
        });
        if !visit(feature.fid().map(|x| x as i64).unwrap_or(0), &props, geometry.as_ref())? {
            break;
        }
    }
    Ok(true)
}
