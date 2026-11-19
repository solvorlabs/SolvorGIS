//! Editing: every operation becomes one reversible [`Patch`] applied atomically with a revision
//! check. Undo applies the inverse patch as a new revision; redo re-applies the patch.
//! Geometry arrives in EPSG:4326 (from the map) and is stored in the dataset CRS.

use std::collections::HashMap;

use anyhow::{Result, anyhow, bail};
use gdal::vector::Geometry;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    crs::{Transformer, crs_definition},
    expr::{self, GeomValues, Row},
    geom,
    import::iso_wkb,
    model::{DatasetKind, DatasetRecord, Feature, FieldDef, FieldType, LineageStep},
    query::{self, scan},
    store::{Change, FeatureStore, HistoryMode, PageRequest, Patch, PatchFeature},
};

pub const MAX_EDIT_FEATURES: usize = 200_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValueChange {
    pub fid: i64,
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewGeoFeature {
    /// GeoJSON geometry in EPSG:4326.
    pub geometry: Value,
    #[serde(default)]
    pub properties: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeometryChange {
    pub fid: i64,
    /// GeoJSON geometry in EPSG:4326.
    pub geometry: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum EditOp {
    #[serde(rename_all = "camelCase")]
    SetValues { changes: Vec<ValueChange> },
    #[serde(rename_all = "camelCase")]
    AddField {
        name: String,
        #[serde(rename = "type")]
        ty: FieldType,
    },
    #[serde(rename_all = "camelCase")]
    DeleteField { name: String },
    /// Field calculator: `field := expression` for the given fids (all rows when None).
    #[serde(rename_all = "camelCase")]
    Calculate {
        field: String,
        expression: String,
        #[serde(default)]
        fids: Option<Vec<i64>>,
        #[serde(default)]
        create_type: Option<FieldType>,
    },
    #[serde(rename_all = "camelCase")]
    Create {
        features: Vec<NewGeoFeature>,
        #[serde(default)]
        allow_invalid: bool,
    },
    #[serde(rename_all = "camelCase")]
    Delete { fids: Vec<i64> },
    /// Reshape / vertex edit / move: replace geometries.
    #[serde(rename_all = "camelCase")]
    SetGeometry {
        changes: Vec<GeometryChange>,
        #[serde(default)]
        allow_invalid: bool,
    },
    /// Move features by a ground distance in metres (east, north).
    #[serde(rename_all = "camelCase")]
    Translate { fids: Vec<i64>, dx_m: f64, dy_m: f64 },
    #[serde(rename_all = "camelCase")]
    Split { fid: i64, line: Value },
    #[serde(rename_all = "camelCase")]
    Merge {
        fids: Vec<i64>,
        #[serde(default)]
        keep: Option<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Explode { fid: i64 },
    /// Repair invalid geometries (all invalid features when `fids` is None).
    #[serde(rename_all = "camelCase")]
    Repair {
        #[serde(default)]
        fids: Option<Vec<i64>>,
    },
    /// Topology-preserving simplification with a tolerance in metres.
    #[serde(rename_all = "camelCase")]
    Simplify {
        #[serde(default)]
        fids: Option<Vec<i64>>,
        tolerance_m: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditRequest {
    pub base_revision: i64,
    #[serde(flatten)]
    pub op: EditOp,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvalidFeature {
    pub fid: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditOutcome {
    pub dataset: DatasetRecord,
    pub label: String,
    pub changed: Vec<i64>,
    pub created: Vec<i64>,
    pub deleted: Vec<i64>,
    /// Features stored despite invalid geometry (`allowInvalid`) or found by validation.
    pub invalid: Vec<InvalidFeature>,
}

struct Ctx<'a> {
    store: &'a dyn FeatureStore,
    rec: DatasetRecord,
    to_native: Option<Transformer>,
}

impl Ctx<'_> {
    fn native(&self, g4326: &Value) -> Result<Geometry> {
        let g = geom::from_geojson(g4326)?;
        if g.is_empty() {
            bail!("the geometry is empty");
        }
        Ok(match &self.to_native {
            Some(t) => Geometry::from_wkb(&t.wkb(&iso_wkb(&g)?)?)?,
            None => g,
        })
    }
    fn feats(&self, fids: &[i64]) -> Result<Vec<Feature>> {
        if fids.len() > MAX_EDIT_FEATURES {
            bail!("an edit can change at most {MAX_EDIT_FEATURES} features at once");
        }
        let found = query::features(self.store, &self.rec, fids)?;
        if found.len() != fids.len() {
            let have: Vec<i64> = found.iter().map(|f| f.fid).collect();
            let missing: Vec<String> =
                fids.iter().filter(|f| !have.contains(f)).take(5).map(i64::to_string).collect();
            bail!("feature {} no longer exists", missing.join(", "));
        }
        Ok(found)
    }
    fn next_fid(&self) -> Result<i64> {
        let p = self.store.page(&self.rec, &PageRequest { desc: true, limit: 1, ..Default::default() })?;
        Ok(p.rows.first().map(|f| f.fid + 1).unwrap_or(1))
    }
    fn all_fids(&self, filter: Option<&str>) -> Result<Vec<i64>> {
        let mut out = Vec::new();
        scan(self.store, &self.rec, query::filter_sql(self.store, &self.rec, filter)?, None, |f| {
            out.push(f.fid);
            if out.len() > MAX_EDIT_FEATURES {
                bail!("an edit can change at most {MAX_EDIT_FEATURES} features at once");
            }
            Ok(true)
        })?;
        Ok(out)
    }
}

fn pf(wkb: Option<&[u8]>, props: Map<String, Value>) -> PatchFeature {
    PatchFeature { wkb: wkb.map(hex::encode), props }
}

fn whole(f: &Feature) -> PatchFeature {
    PatchFeature::from_feature(f)
}

fn check_valid(g: &Geometry, allow_invalid: bool, fid: i64, invalid: &mut Vec<InvalidFeature>) -> Result<()> {
    if let Some(reason) = geom::invalid_reason(g) {
        if !allow_invalid {
            bail!("{reason}");
        }
        invalid.push(InvalidFeature { fid, reason });
    }
    Ok(())
}

/// Geodesic measures of a native geometry (for `$area`, `$length` …).
fn measures(g: &Geometry, to4326: &Option<Transformer>) -> Result<GeomValues> {
    let g4326 = match to4326 {
        Some(t) => Geometry::from_wkb(&t.wkb(&iso_wkb(g)?)?)?,
        None => g.clone(),
    };
    let mut gg = g4326.clone();
    gg.set_spatial_ref(gdal::spatial_ref::SpatialRef::from_epsg(4326)?);
    let (area, len) = geom::geodesic_measures(&gg);
    let c = geom::point_on_surface(&g4326).ok().map(|p| p.get_point(0));
    let d = geom::dim(&g4326);
    Ok(GeomValues {
        area_m2: area,
        length_m: if d == 1 { len } else { None },
        perimeter_m: if d == 2 { len } else { None },
        x: c.map(|p| p.0),
        y: c.map(|p| p.1),
        geometry_type: Some(g4326.geometry_name()),
    })
}

/// Ground metres → CRS units: metres for projected CRS, else through a local UTM zone.
fn metres_to_units(rec: &DatasetRecord) -> Result<Option<f64>> {
    let srs = crate::store::gpkg::spatial_ref(rec)?.ok_or_else(|| anyhow!("the layer has no CRS"))?;
    if srs.is_projected() { Ok(Some(1.0 / srs.linear_units())) } else { Ok(None) }
}

fn utm_for(rec: &DatasetRecord) -> String {
    let (lon, lat) = rec.bbox.map(|b| ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0)).unwrap_or((0.0, 0.0));
    let zone = (((lon + 180.0) / 6.0).floor() as i32).clamp(0, 59) + 1;
    format!("EPSG:{}", if lat >= 0.0 { 32600 + zone } else { 32700 + zone })
}

/// Build the patch for an operation.
fn build(ctx: &Ctx, op: &EditOp) -> Result<(String, Patch, Vec<InvalidFeature>, Option<LineageStep>)> {
    let mut patch = Patch::default();
    let mut invalid = Vec::new();
    let mut lineage = None;
    let rec = &ctx.rec;
    let label = match op {
        EditOp::SetValues { changes } => {
            let fids: Vec<i64> = changes.iter().map(|c| c.fid).collect();
            let feats: HashMap<i64, Feature> = ctx.feats(&fids)?.into_iter().map(|f| (f.fid, f)).collect();
            for c in changes {
                let f = &feats[&c.fid];
                let mut before = Map::new();
                let mut after = Map::new();
                for (k, v) in &c.values {
                    let fd = rec.field(k).ok_or_else(|| anyhow!("unknown field \"{k}\""))?;
                    let v = expr::coerce(v, fd.ty).map_err(|e| anyhow!("feature {}: {k}: {e}", c.fid))?;
                    before.insert(k.clone(), f.props.get(k).cloned().unwrap_or(Value::Null));
                    after.insert(k.clone(), v);
                }
                patch.changes.push(Change {
                    fid: c.fid,
                    before: Some(pf(None, before)),
                    after: Some(pf(None, after)),
                });
            }
            if changes.len() == 1 {
                format!("Edit feature {}", changes[0].fid)
            } else {
                format!("Edit {} features", changes.len())
            }
        }
        EditOp::AddField { name, ty } => {
            patch.add_fields.push(FieldDef { name: name.trim().to_string(), ty: *ty });
            format!("Add field \"{}\"", name.trim())
        }
        EditOp::DeleteField { name } => {
            let fd = rec.field(name).ok_or_else(|| anyhow!("unknown field \"{name}\""))?.clone();
            patch.drop_fields.push(fd);
            scan(ctx.store, rec, None, None, |f| {
                if let Some(v) = f.props.get(name).filter(|v| !v.is_null()) {
                    let mut m = Map::new();
                    m.insert(name.clone(), v.clone());
                    // Inverse (undo) adds the field back, then restores these values.
                    patch.changes.push(Change {
                        fid: f.fid,
                        before: Some(pf(None, m)),
                        after: Some(pf(None, Map::new())),
                    });
                }
                Ok(true)
            })?;
            format!("Delete field \"{name}\"")
        }
        EditOp::Calculate { field, expression, fids, create_type } => {
            let mut schema = rec.fields.clone();
            let ty = match (rec.field(field), create_type) {
                (Some(fd), _) => fd.ty,
                (None, Some(t)) => {
                    let fd = FieldDef { name: field.trim().to_string(), ty: *t };
                    patch.add_fields.push(fd.clone());
                    schema.push(fd);
                    *t
                }
                (None, None) => bail!("unknown field \"{field}\"; choose a type to create it"),
            };
            let e = expr::parse_checked(expression, &rec.fields)?;
            let targets = match fids {
                Some(f) => f.clone(),
                None => ctx.all_fids(None)?,
            };
            let to4326 = if rec.epsg == Some(4326) {
                None
            } else {
                Some(Transformer::new(&crs_definition(rec), "EPSG:4326", rec.bbox)?)
            };
            let needs_geom = expression.contains('$');
            let is_new = rec.field(field).is_none();
            for chunk in targets.chunks(1000) {
                for f in ctx.feats(chunk)? {
                    let gv = match (&f.wkb, needs_geom) {
                        (Some(w), true) => measures(&Geometry::from_wkb(w)?, &to4326)?,
                        _ => GeomValues::default(),
                    };
                    let v = expr::eval(&e, &Row { fid: f.fid, props: &f.props, geom: &gv })?;
                    let v = expr::coerce(&v, ty)
                        .map_err(|err| anyhow!("feature {}: result {v} does not fit {ty:?}: {err}", f.fid))?;
                    let mut before = Map::new();
                    if !is_new {
                        before.insert(field.clone(), f.props.get(field).cloned().unwrap_or(Value::Null));
                    }
                    let mut after = Map::new();
                    after.insert(field.trim().to_string(), v);
                    patch.changes.push(Change {
                        fid: f.fid,
                        before: Some(pf(None, before)),
                        after: Some(pf(None, after)),
                    });
                }
            }
            let _ = schema;
            format!("Calculate \"{field}\" = {expression} ({} features)", targets.len())
        }
        EditOp::Create { features, allow_invalid } => {
            for (fid, nf) in (ctx.next_fid()?..).zip(features.iter()) {
                let g = ctx.native(&nf.geometry)?;
                check_valid(&g, *allow_invalid, fid, &mut invalid)?;
                let mut props = Map::new();
                for (k, v) in &nf.properties {
                    let fd = rec.field(k).ok_or_else(|| anyhow!("unknown field \"{k}\""))?;
                    props.insert(k.clone(), expr::coerce(v, fd.ty)?);
                }
                patch.changes.push(Change { fid, before: None, after: Some(pf(Some(&iso_wkb(&g)?), props)) });
            }
            if features.len() == 1 {
                "Add feature".into()
            } else {
                format!("Add {} features", features.len())
            }
        }
        EditOp::Delete { fids } => {
            for f in ctx.feats(fids)? {
                patch.changes.push(Change { fid: f.fid, before: Some(whole(&f)), after: None });
            }
            if fids.len() == 1 {
                format!("Delete feature {}", fids[0])
            } else {
                format!("Delete {} features", fids.len())
            }
        }
        EditOp::SetGeometry { changes, allow_invalid } => {
            let fids: Vec<i64> = changes.iter().map(|c| c.fid).collect();
            let feats: HashMap<i64, Feature> = ctx.feats(&fids)?.into_iter().map(|f| (f.fid, f)).collect();
            for c in changes {
                let g = ctx.native(&c.geometry)?;
                check_valid(&g, *allow_invalid, c.fid, &mut invalid)?;
                let before = feats[&c.fid].wkb.clone();
                patch.changes.push(Change {
                    fid: c.fid,
                    before: Some(pf(before.as_deref(), Map::new())),
                    after: Some(pf(Some(&iso_wkb(&g)?), Map::new())),
                });
            }
            if changes.len() == 1 {
                format!("Reshape feature {}", changes[0].fid)
            } else {
                format!("Move {} features", changes.len())
            }
        }
        EditOp::Translate { fids, dx_m, dy_m } => {
            if !(dx_m.is_finite() && dy_m.is_finite()) {
                bail!("invalid offset");
            }
            let feats = ctx.feats(fids)?;
            let per_unit = metres_to_units(rec)?;
            for f in feats {
                let Some(w) = &f.wkb else { continue };
                let moved = match per_unit {
                    Some(k) => geom::translate(w, dx_m * k, dy_m * k)?,
                    None => {
                        let utm = utm_for(rec);
                        let to = Transformer::new(&crs_definition(rec), &utm, rec.bbox)?;
                        let back = Transformer::new(&utm, &crs_definition(rec), rec.bbox)?;
                        back.wkb(&geom::translate(&to.wkb(w)?, *dx_m, *dy_m)?)?
                    }
                };
                patch.changes.push(Change {
                    fid: f.fid,
                    before: Some(pf(Some(w), Map::new())),
                    after: Some(pf(Some(&moved), Map::new())),
                });
            }
            format!(
                "Move {} feature{} by {dx_m:.1} m, {dy_m:.1} m",
                fids.len(),
                if fids.len() == 1 { "" } else { "s" }
            )
        }
        EditOp::Split { fid, line } => {
            let f = ctx.feats(&[*fid])?.remove(0);
            let g = Geometry::from_wkb(
                f.wkb.as_deref().ok_or_else(|| anyhow!("feature {fid} has no geometry"))?,
            )?;
            let cutter = ctx.native(line)?;
            let parts = geom::split(&g, &cutter)?;
            patch.changes.push(Change { fid: *fid, before: Some(whole(&f)), after: None });
            for (next, p) in (ctx.next_fid()?..).zip(parts.iter()) {
                patch.changes.push(Change {
                    fid: next,
                    before: None,
                    after: Some(pf(Some(&iso_wkb(p)?), f.props.clone())),
                });
            }
            format!("Split feature {fid} into {}", parts.len())
        }
        EditOp::Merge { fids, keep } => {
            let feats = ctx.feats(fids)?;
            let geoms: Vec<Geometry> = feats
                .iter()
                .filter_map(|f| f.wkb.as_deref().and_then(|w| Geometry::from_wkb(w).ok()))
                .collect();
            let merged = geom::merge(&geoms)?;
            let keep = keep.unwrap_or(fids[0]);
            let props = feats
                .iter()
                .find(|f| f.fid == keep)
                .ok_or_else(|| anyhow!("feature {keep} is not part of the merge"))?
                .props
                .clone();
            for f in &feats {
                patch.changes.push(Change { fid: f.fid, before: Some(whole(f)), after: None });
            }
            patch.changes.push(Change {
                fid: ctx.next_fid()?,
                before: None,
                after: Some(pf(Some(&iso_wkb(&merged)?), props)),
            });
            format!("Merge {} features", fids.len())
        }
        EditOp::Explode { fid } => {
            let f = ctx.feats(&[*fid])?.remove(0);
            let g = Geometry::from_wkb(
                f.wkb.as_deref().ok_or_else(|| anyhow!("feature {fid} has no geometry"))?,
            )?;
            let parts = geom::explode(&g);
            if parts.len() < 2 {
                bail!("feature {fid} has a single part");
            }
            patch.changes.push(Change { fid: *fid, before: Some(whole(&f)), after: None });
            for (next, p) in (ctx.next_fid()?..).zip(parts.iter()) {
                patch.changes.push(Change {
                    fid: next,
                    before: None,
                    after: Some(pf(Some(&iso_wkb(p)?), f.props.clone())),
                });
            }
            format!("Explode feature {fid} into {} parts", parts.len())
        }
        EditOp::Repair { fids } => {
            let targets = match fids {
                Some(f) => f.clone(),
                None => ctx.all_fids(None)?,
            };
            let mut n = 0;
            for chunk in targets.chunks(1000) {
                for f in ctx.feats(chunk)? {
                    let Some(w) = &f.wkb else { continue };
                    let g = Geometry::from_wkb(w)?;
                    if g.is_valid() {
                        continue;
                    }
                    let fixed = geom::repair(&g)?;
                    patch.changes.push(Change {
                        fid: f.fid,
                        before: Some(pf(Some(w), Map::new())),
                        after: Some(pf(Some(&iso_wkb(&fixed)?), Map::new())),
                    });
                    n += 1;
                }
            }
            if n == 0 {
                bail!("no invalid geometries to repair");
            }
            lineage = Some(LineageStep::new(
                "repair",
                json!({"method": "GEOS MakeValid (structure)", "features": n, "revision": rec.revision + 1}),
            ));
            format!("Repair {n} geometr{}", if n == 1 { "y" } else { "ies" })
        }
        EditOp::Simplify { fids, tolerance_m } => {
            if !(tolerance_m.is_finite() && *tolerance_m > 0.0) {
                bail!("tolerance must be a positive number of metres");
            }
            let targets = match fids {
                Some(f) => f.clone(),
                None => ctx.all_fids(None)?,
            };
            let per_unit = metres_to_units(rec)?;
            let (to, back) = if per_unit.is_none() {
                let utm = utm_for(rec);
                (
                    Some(Transformer::new(&crs_definition(rec), &utm, rec.bbox)?),
                    Some(Transformer::new(&utm, &crs_definition(rec), rec.bbox)?),
                )
            } else {
                (None, None)
            };
            let mut n = 0;
            for chunk in targets.chunks(1000) {
                for f in ctx.feats(chunk)? {
                    let Some(w) = &f.wkb else { continue };
                    let simplified = match (&to, &back, per_unit) {
                        (Some(to), Some(back), _) => {
                            let g = Geometry::from_wkb(&to.wkb(w)?)?;
                            back.wkb(&iso_wkb(&geom::simplify(&g, *tolerance_m)?)?)?
                        }
                        (_, _, Some(k)) => {
                            iso_wkb(&geom::simplify(&Geometry::from_wkb(w)?, tolerance_m * k)?)?
                        }
                        _ => unreachable!(),
                    };
                    if &simplified != w {
                        patch.changes.push(Change {
                            fid: f.fid,
                            before: Some(pf(Some(w), Map::new())),
                            after: Some(pf(Some(&simplified), Map::new())),
                        });
                        n += 1;
                    }
                }
            }
            lineage = Some(LineageStep::new(
                "simplify",
                json!({"method": "GEOS topology-preserving", "toleranceM": tolerance_m, "features": n, "revision": rec.revision + 1}),
            ));
            format!("Simplify {n} features ({tolerance_m} m)")
        }
    };
    Ok((label, patch, invalid, lineage))
}

fn ctx<'a>(store: &'a dyn FeatureStore, id: &str) -> Result<Ctx<'a>> {
    let rec = store.get(id)?;
    if rec.kind != DatasetKind::Vector {
        bail!("rasters cannot be edited");
    }
    if rec.source.get("readOnly").and_then(Value::as_bool).unwrap_or(false) {
        bail!("this layer is a read-only snapshot; make a working copy to edit it");
    }
    let to_native = if rec.epsg == Some(4326) {
        None
    } else {
        Some(Transformer::new("EPSG:4326", &crs_definition(&rec), rec.bbox)?)
    };
    Ok(Ctx { store, rec, to_native })
}

fn summarize(patch: &Patch) -> (Vec<i64>, Vec<i64>, Vec<i64>) {
    let (mut c, mut n, mut d) = (vec![], vec![], vec![]);
    for ch in &patch.changes {
        match (&ch.before, &ch.after) {
            (None, Some(_)) => n.push(ch.fid),
            (Some(_), None) => d.push(ch.fid),
            _ => c.push(ch.fid),
        }
    }
    (c, n, d)
}

pub fn apply_edit(store: &dyn FeatureStore, id: &str, req: &EditRequest) -> Result<EditOutcome> {
    let c = ctx(store, id)?;
    if c.rec.revision != req.base_revision {
        return Err(
            crate::store::StoreError::Conflict { current: c.rec.revision, base: req.base_revision }.into()
        );
    }
    let (label, patch, invalid, lineage) = build(&c, &req.op)?;
    if patch.is_empty() {
        bail!("nothing to change");
    }
    let dataset = store.apply(id, req.base_revision, &patch, HistoryMode::Push(label.clone()), lineage)?;
    let (changed, created, deleted) = summarize(&patch);
    Ok(EditOutcome { dataset, label, changed, created, deleted, invalid })
}

pub fn undo(store: &dyn FeatureStore, id: &str, base_revision: i64) -> Result<EditOutcome> {
    let hist = store.history(id)?;
    let entry = hist.iter().rev().find(|h| h.state == "done").ok_or_else(|| anyhow!("nothing to undo"))?;
    let inv = entry.patch.inverse();
    let dataset = store.apply(id, base_revision, &inv, HistoryMode::Undo(entry.seq), None)?;
    let (changed, created, deleted) = summarize(&inv);
    Ok(EditOutcome {
        dataset,
        label: format!("Undo: {}", entry.label),
        changed,
        created,
        deleted,
        invalid: vec![],
    })
}

pub fn redo(store: &dyn FeatureStore, id: &str, base_revision: i64) -> Result<EditOutcome> {
    let hist = store.history(id)?;
    let entry = hist.iter().find(|h| h.state == "undone").ok_or_else(|| anyhow!("nothing to redo"))?;
    let dataset = store.apply(id, base_revision, &entry.patch, HistoryMode::Redo(entry.seq), None)?;
    let (changed, created, deleted) = summarize(&entry.patch);
    Ok(EditOutcome {
        dataset,
        label: format!("Redo: {}", entry.label),
        changed,
        created,
        deleted,
        invalid: vec![],
    })
}

/// Invalid geometries in a dataset (or among `fids`).
pub fn validate(store: &dyn FeatureStore, id: &str, fids: Option<Vec<i64>>) -> Result<Vec<InvalidFeature>> {
    let rec = store.get(id)?;
    let mut out = Vec::new();
    let mut check = |f: Feature| -> Result<bool> {
        if let Some(w) = &f.wkb
            && let Some(reason) = geom::invalid_reason(&Geometry::from_wkb(w)?)
        {
            out.push(InvalidFeature { fid: f.fid, reason });
        }
        Ok(out.len() < 10_000)
    };
    match fids {
        Some(f) => {
            for x in query::features(store, &rec, &f)? {
                check(x)?;
            }
        }
        None => scan(store, &rec, None, None, check)?,
    }
    Ok(out)
}
