//! Reading inputs into the working CRS and writing results.

use std::{collections::BTreeSet, fmt::Write as _, path::Path};

use gdal::{
    Dataset, DriverManager,
    spatial_ref::{AxisMappingStrategy, SpatialRef},
    vector::{
        Feature as OgrFeature, Geometry, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType,
        OwnedLayer, geometry_type_has_m, geometry_type_has_z,
    },
};
use rstar::{AABB, RTree, primitives::GeomWithData, primitives::Rectangle};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::{InvalidPolicy, JobError, LayerFile, Options};
use crate::{
    crs::{self, Transformer},
    expr, geom,
    import::{base_name, combine_types, iso_wkb, iso_wkb_into},
    model::{FieldDef, FieldType, sanitize_field_names},
    probe::{feature_field, feature_geometry, layer_fields},
};

pub type R<T> = Result<T, JobError>;

pub fn err(e: impl Into<anyhow::Error>) -> JobError {
    JobError::from_anyhow(&e.into())
}

/// An input layer before loading: CRS and extent.
pub struct LayerMeta {
    pub file: LayerFile,
    pub crs_def: String,
    pub fields: Vec<FieldDef>,
    /// [w, s, e, n] in EPSG:4326 (restricted to the AOI when one is given).
    pub extent: Option<[f64; 4]>,
    pub feature_count: u64,
}

pub fn open(file: &LayerFile, aoi: Option<[f64; 4]>) -> R<LayerMeta> {
    let ds = Dataset::open(&file.path)
        .map_err(|e| JobError::new("missing_resource", format!("{} could not be opened: {e}", file.label)))?;
    let layer = ds.layer_by_name(&file.layer).map_err(|_| {
        JobError::new("missing_resource", format!("{} has no layer {}", file.label, file.layer))
    })?;
    let srs = layer.spatial_ref().ok_or_else(|| {
        JobError::new("invalid_crs", format!("{} has no coordinate reference system", file.label))
            .action("Set the layer's CRS (reproject or re-import it with a CRS) and run again.")
    })?;
    let info = crs::identify(&srs);
    let crs_def = info.epsg.map(|e| format!("EPSG:{e}")).unwrap_or(info.wkt);
    let (names, types) = layer_fields(&layer);
    let fields = names.into_iter().zip(types).map(|(name, ty)| FieldDef { name, ty }).collect();
    let extent = match layer.try_get_extent().ok().flatten() {
        Some(e) if crs_def == "EPSG:4326" => Some([e.MinX, e.MinY, e.MaxX, e.MaxY]),
        Some(e) => Transformer::new(&crs_def, "EPSG:4326", None)
            .ok()
            .and_then(|t| t.bbox([e.MinX, e.MinY, e.MaxX, e.MaxY]).ok()),
        None => None,
    };
    let extent = match (extent, aoi) {
        (Some(e), Some(a)) => Some([e[0].max(a[0]), e[1].max(a[1]), e[2].min(a[2]), e[3].min(a[3])]),
        (e, a) => e.or(a),
    };
    Ok(LayerMeta { file: file.clone(), crs_def, fields, extent, feature_count: layer.feature_count() })
}

/// The projected CRS all metric work of a job runs in.
#[derive(Debug, Clone)]
pub struct Working {
    pub def: String,
    /// "native" (the inputs' own metric projected CRS), "utm" (scale error ≤ 0.04 % inside the
    /// zone) or "laea" (equal-area, distances approximate far from the centre).
    pub kind: &'static str,
    pub aoi: [f64; 4],
}

impl Working {
    /// Bound on the planar/true distance ratio inside the job extent (for exact candidate search).
    pub fn scale_margin(&self) -> f64 {
        match self.kind {
            "utm" => 1.002,
            "native" => 1.01,
            _ => 1.06,
        }
    }
}

/// True for a projected CRS in metres that keeps distances (not a Mercator variant).
fn metric_projected(def: &str) -> bool {
    if ["EPSG:3857", "EPSG:900913", "EPSG:3395", "EPSG:3785"].contains(&def) {
        return false;
    }
    match SpatialRef::from_definition(def) {
        Ok(s) => {
            s.is_projected()
                && (s.linear_units() - 1.0).abs() < 1e-9
                && !s.to_proj4().unwrap_or_default().contains("+proj=merc")
        }
        Err(_) => false,
    }
}

/// The working CRS for a set of inputs: their own CRS when they share one metric projected
/// CRS (no transformation at all), otherwise UTM / LAEA from the combined extent.
pub fn working_for(metas: &[LayerMeta]) -> R<Working> {
    let mut w = working_crs(&metas.iter().map(|m| m.extent).collect::<Vec<_>>())?;
    if let Some(first) = metas.first()
        && metas.iter().all(|m| m.crs_def == first.crs_def)
        && metric_projected(&first.crs_def)
    {
        w.def = first.crs_def.clone();
        w.kind = "native";
    }
    Ok(w)
}

pub fn working_crs(extents: &[Option<[f64; 4]>]) -> R<Working> {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for e in extents.iter().flatten() {
        b = [b[0].min(e[0]), b[1].min(e[1]), b[2].max(e[2]), b[3].max(e[3])];
    }
    if !b.iter().all(|v| v.is_finite()) || b[0] > b[2] || b[1] > b[3] {
        return Err(JobError::new("invalid_input", "the inputs have no features in the chosen area")
            .action("Choose a larger area or check the inputs."));
    }
    let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
    if b[2] - b[0] <= 12.0 && cy.abs() <= 80.0 && b[1] >= -80.0 && b[3] <= 84.0 {
        let zone = (((cx + 180.0) / 6.0).floor() as i32).clamp(0, 59) + 1;
        let epsg = if cy >= 0.0 { 32600 + zone } else { 32700 + zone };
        Ok(Working { def: format!("EPSG:{epsg}"), kind: "utm", aoi: b })
    } else {
        Ok(Working {
            def: format!(
                "+proj=laea +lat_0={cy:.6} +lon_0={cx:.6} +x_0=0 +y_0=0 +datum=WGS84 +units=m +no_defs +type=crs"
            ),
            kind: "laea",
            aoi: b,
        })
    }
}

/// A feature in the working CRS.
pub struct Feat {
    pub fid: i64,
    pub geom: Option<Geometry>,
    pub props: Map<String, Value>,
}

pub struct Layer {
    pub label: String,
    pub crs_def: String,
    pub fields: Vec<FieldDef>,
    pub feats: Vec<Feat>,
    /// Invalid input geometries repaired / skipped under the invalid-geometry policy.
    pub repaired: u64,
    pub skipped: u64,
}

impl Layer {
    pub fn dimension(&self) -> Option<u32> {
        self.feats.iter().filter_map(|f| f.geom.as_ref()).map(geom::dim).max()
    }
}

/// Load a layer into the working CRS: AOI and attribute filter applied, invalid geometries
/// handled by `options.invalid` (asks when unset and any are found).
pub fn load(
    meta: &LayerMeta,
    w: &Working,
    filter: Option<&str>,
    o: &Options,
    ctx: &mut super::Ctx,
) -> R<Layer> {
    let ds = Dataset::open(&meta.file.path).map_err(err)?;
    let mut layer = ds.layer_by_name(&meta.file.layer).map_err(err)?;
    if let Some(a) = o.aoi {
        let b = if meta.crs_def == "EPSG:4326" {
            a
        } else {
            Transformer::new("EPSG:4326", &meta.crs_def, Some(a)).and_then(|t| t.bbox(a)).map_err(err)?
        };
        layer.set_spatial_filter_rect(b[0], b[1], b[2], b[3]);
    }
    let expr = filter
        .map(|f| expr::parse_checked(f, &meta.fields))
        .transpose()
        .map_err(|e| JobError::new("invalid_input", format!("filter on {}: {e:#}", meta.file.label)))?;
    let t = if meta.crs_def == w.def {
        None
    } else {
        Some(Transformer::new(&meta.crs_def, &w.def, Some(w.aoi)).map_err(err)?)
    };
    let types: Vec<FieldType> = meta.fields.iter().map(|f| f.ty).collect();
    let total = meta.feature_count;
    ctx.stage(&format!("reading {}", meta.file.label), Some(total));
    let mut feats = Vec::new();
    let mut invalid = Vec::new();
    let empty = expr::GeomValues::default();
    for (n, f) in layer.features().enumerate() {
        if n % 2000 == 0 {
            ctx.step(n as u64)?;
        }
        let mut props = Map::new();
        for (i, fd) in meta.fields.iter().enumerate() {
            props.insert(fd.name.clone(), feature_field(&f, i, types[i]));
        }
        let fid = f.fid().map(|v| v as i64).unwrap_or(n as i64 + 1);
        if let Some(e) = &expr {
            let row = expr::Row { fid, props: &props, geom: &empty };
            if expr::eval(e, &row).map_err(err)? != Value::Bool(true) {
                continue;
            }
        }
        let geom = match feature_geometry(&f) {
            Some(g) if !g.is_empty() => {
                let g = match &t {
                    Some(t) => {
                        Geometry::from_wkb(&t.wkb(&iso_wkb(g).map_err(err)?).map_err(err)?).map_err(err)?
                    }
                    None => g.clone(),
                };
                if geom::dim(&g) > 0 && !g.is_valid() {
                    invalid.push(feats.len());
                }
                Some(g)
            }
            _ => None,
        };
        feats.push(Feat { fid, geom, props });
    }
    let (mut repaired, mut skipped) = (0, 0);
    if !invalid.is_empty() {
        match o.invalid {
            None => {
                return Err(JobError::choice(
                    "options.invalid",
                    format!("{} has {} invalid geometries", meta.file.label, invalid.len()),
                    &[("repair", "Repair them (make valid)"), ("skip", "Leave them out"), ("fail", "Stop")],
                ));
            }
            Some(InvalidPolicy::Fail) => {
                let fid = feats[invalid[0]].fid;
                return Err(JobError::new(
                    "invalid_geometry",
                    format!(
                        "{} has {} invalid geometries (first: feature {fid})",
                        meta.file.label,
                        invalid.len()
                    ),
                )
                .action("Repair the layer (Edit → Repair) or choose 'repair' for invalid geometries."));
            }
            Some(InvalidPolicy::Repair) => {
                for &i in &invalid {
                    let g = feats[i].geom.take().expect("invalid geometry present");
                    feats[i].geom = Some(geom::repair(&g).map_err(|e| {
                        JobError::new("invalid_geometry", format!("feature {}: {e:#}", feats[i].fid))
                    })?);
                    repaired += 1;
                }
            }
            Some(InvalidPolicy::Skip) => {
                let drop: BTreeSet<usize> = invalid.iter().copied().collect();
                skipped = drop.len() as u64;
                feats = feats
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| !drop.contains(i))
                    .map(|(_, f)| f)
                    .collect();
            }
        }
    }
    feats.sort_by_key(|f| f.fid);
    Ok(Layer {
        label: meta.file.label.clone(),
        crs_def: meta.crs_def.clone(),
        fields: meta.fields.clone(),
        feats,
        repaired,
        skipped,
    })
}

/// Open every input (`(file, input name)`, primary first), choose the working CRS from their
/// extents and load them. `options.filter` applies to the primary input, `options.filters` to
/// the others by name.
pub fn load_all(files: &[(&LayerFile, &str)], o: &Options, ctx: &mut super::Ctx) -> R<(Working, Vec<Layer>)> {
    let metas: Vec<LayerMeta> = files.iter().map(|(f, _)| open(f, o.aoi)).collect::<R<_>>()?;
    let w = working_for(&metas)?;
    let mut layers = Vec::new();
    for (i, (m, (_, name))) in metas.iter().zip(files).enumerate() {
        let filter = if i == 0 { o.filter.as_deref() } else { o.filters.get(*name).map(String::as_str) };
        layers.push(load(m, &w, filter, o, ctx)?);
    }
    Ok((w, layers))
}

pub type Indexed = GeomWithData<Rectangle<[f64; 2]>, usize>;

/// R-tree over feature envelopes (index into `feats`).
pub fn index(feats: &[Feat]) -> RTree<Indexed> {
    RTree::bulk_load(
        feats
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.geom.as_ref().map(|g| (i, geom::bounds(g))))
            .map(|(i, b)| GeomWithData::new(Rectangle::from_corners([b[0], b[1]], [b[2], b[3]]), i))
            .collect(),
    )
}

pub fn envelope(b: [f64; 4], grow: f64) -> AABB<[f64; 2]> {
    AABB::from_corners([b[0] - grow, b[1] - grow], [b[2] + grow, b[3] + grow])
}

/// Candidates whose envelope intersects `g`'s envelope grown by `grow`, sorted by input order.
pub fn candidates(tree: &RTree<Indexed>, g: &Geometry, grow: f64) -> Vec<usize> {
    let mut v = Vec::new();
    candidates_into(tree, g, grow, &mut v);
    v
}

pub fn candidates_into(tree: &RTree<Indexed>, g: &Geometry, grow: f64, v: &mut Vec<usize>) {
    v.clear();
    v.extend(tree.locate_in_envelope_intersecting(&envelope(geom::bounds(g), grow)).map(|c| c.data));
    v.sort_unstable();
}

/// Fields of a second layer, prefixed and kept distinct from the first layer's names.
pub fn joined_fields(
    base: &[FieldDef],
    other: &[FieldDef],
    prefix: &str,
) -> (Vec<FieldDef>, Vec<(String, String)>) {
    let mut names: Vec<String> = base.iter().map(|f| f.name.clone()).collect();
    let wanted: Vec<String> = other.iter().map(|f| format!("{prefix}{}", f.name)).collect();
    names.extend(wanted);
    let clean = sanitize_field_names(&names);
    let mut out = base.to_vec();
    let mut map = Vec::new();
    for (i, f) in other.iter().enumerate() {
        let n = clean[base.len() + i].clone();
        out.push(FieldDef { name: n.clone(), ty: f.ty });
        map.push((f.name.clone(), n));
    }
    (out, map)
}

/// Result writer: geometries in the working CRS are written back in `out_crs`.
pub struct Writer {
    layer: OwnedLayer,
    t: Option<Transformer>,
    pub fields: Vec<FieldDef>,
    hashes: Vec<[u8; 32]>,
    types: BTreeSet<String>,
    seen_types: BTreeSet<OGRwkbGeometryType::Type>,
    geometry_wkb: Vec<u8>,
    property_json: String,
    pub count: u64,
    pub path: std::path::PathBuf,
    pub out_crs: String,
    grid: Option<f64>,
}

pub const RESULT_LAYER: &str = "result";

impl Writer {
    pub fn create(
        dir: &Path,
        fields: Vec<FieldDef>,
        w: &Working,
        out_crs: &str,
        grid: Option<f64>,
    ) -> R<Self> {
        let path = dir.join("result.gpkg");
        let _ = std::fs::remove_file(&path);
        let drv = DriverManager::get_driver_by_name("GPKG").map_err(err)?;
        let mut ds = drv.create_vector_only(&path).map_err(err)?;
        let mut srs = SpatialRef::from_definition(out_crs).map_err(err)?;
        srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        let names = sanitize_field_names(&fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>());
        let fields: Vec<FieldDef> =
            fields.into_iter().zip(names).map(|(f, name)| FieldDef { name, ty: f.ty }).collect();
        {
            let layer = ds
                .create_layer(LayerOptions {
                    name: RESULT_LAYER,
                    srs: Some(&srs),
                    ty: OGRwkbGeometryType::wkbUnknown,
                    options: Some(&["FID=fid", "GEOMETRY_NAME=geom"]),
                })
                .map_err(err)?;
            let defs: Vec<(&str, OGRFieldType::Type)> = fields
                .iter()
                .map(|f| {
                    (
                        f.name.as_str(),
                        match f.ty {
                            FieldType::Integer | FieldType::Boolean => OGRFieldType::OFTInteger64,
                            FieldType::Real => OGRFieldType::OFTReal,
                            FieldType::Text => OGRFieldType::OFTString,
                            FieldType::Date => OGRFieldType::OFTDate,
                            FieldType::DateTime => OGRFieldType::OFTDateTime,
                        },
                    )
                })
                .collect();
            layer.create_defn_fields(&defs).map_err(err)?;
        }
        // SAFETY: valid dataset handle; committed in `finish`.
        unsafe { gdal_sys::GDALDatasetStartTransaction(ds.c_dataset(), 0) };
        let t = if out_crs == w.def {
            None
        } else {
            Some(Transformer::new(&w.def, out_crs, Some(w.aoi)).map_err(err)?)
        };
        Ok(Self {
            layer: ds.into_layer_by_name(RESULT_LAYER).map_err(err)?,
            t,
            fields,
            hashes: Vec::new(),
            types: BTreeSet::new(),
            seen_types: BTreeSet::new(),
            geometry_wkb: Vec::new(),
            property_json: String::new(),
            count: 0,
            path,
            out_crs: out_crs.into(),
            grid,
        })
    }

    /// Write one feature; `props` keys are the field names passed to `create` (before sanitizing).
    pub fn write(&mut self, g: Option<&Geometry>, props: &[Value]) -> R<()> {
        let mut of = OgrFeature::new(self.layer.defn()).map_err(err)?;
        let mut h = Sha256::new();
        if let Some(g) = g {
            let snapped =
                self.grid.filter(|s| *s > 0.0).map(|s| geom::set_precision(g, s)).transpose().map_err(err)?;
            let g = snapped.as_ref().unwrap_or(g);
            iso_wkb_into(g, &mut self.geometry_wkb).map_err(err)?;
            if let Some(t) = &self.t {
                self.geometry_wkb = t.wkb(&self.geometry_wkb).map_err(err)?;
            }
            h.update(&self.geometry_wkb);
            if self.seen_types.insert(geom::base_type(g)) {
                self.types.insert(base_name(g));
            }
            let ty = g.geometry_type();
            if self.t.is_none() && !geometry_type_has_z(ty) && !geometry_type_has_m(ty) {
                // SAFETY: both handles are valid. OGR_F_SetGeometry copies the geometry.
                let code = unsafe { gdal_sys::OGR_F_SetGeometry(of.c_feature(), g.c_geometry()) };
                if code != gdal_sys::OGRErr::OGRERR_NONE {
                    return Err(err(gdal::errors::GdalError::OgrError {
                        err: code,
                        method_name: "OGR_F_SetGeometry",
                    }));
                }
            } else {
                of.set_geometry(Geometry::from_wkb(&self.geometry_wkb).map_err(err)?).map_err(err)?;
            }
        }
        for (i, fd) in self.fields.iter().enumerate() {
            let v = props.get(i).unwrap_or(&Value::Null);
            h.update(fd.name.as_bytes());
            self.property_json.clear();
            write!(&mut self.property_json, "{v}").expect("writing to a string cannot fail");
            h.update(self.property_json.as_bytes());
            match v {
                Value::Null => of.set_field_null(i),
                Value::Bool(b) => of.set_field_integer64(i, *b as i64),
                Value::Number(n) if fd.ty == FieldType::Real => {
                    of.set_field_double(i, n.as_f64().unwrap_or(0.0))
                }
                Value::Number(n) => match n.as_i64() {
                    Some(x) => of.set_field_integer64(i, x),
                    None => of.set_field_double(i, n.as_f64().unwrap_or(0.0)),
                },
                Value::String(s) => of.set_field_string(i, s),
                _ => of.set_field_string(i, &self.property_json),
            }
            .map_err(err)?;
        }
        of.create(&self.layer).map_err(err)?;
        self.hashes.push(h.finalize().into());
        self.count += 1;
        Ok(())
    }

    /// Commit and return (geometry type, digest). The digest ignores feature order.
    pub fn finish(mut self) -> R<(String, String, std::path::PathBuf)> {
        let ds = self.layer.into_dataset();
        // SAFETY: valid dataset handle with the transaction started in `create`.
        if unsafe { gdal_sys::GDALDatasetCommitTransaction(ds.c_dataset()) } != gdal_sys::OGRErr::OGRERR_NONE
        {
            return Err(JobError::new("internal", "writing the result failed"));
        }
        self.hashes.sort_unstable();
        let mut h = Sha256::new();
        for x in &self.hashes {
            h.update(x);
        }
        Ok((combine_types(&self.types), hex::encode(h.finalize()), self.path))
    }
}

/// Assemble a vector `RunOutput` from a finished writer.
pub fn vector_output(
    w: Writer,
    working: &Working,
    stats: Map<String, Value>,
    warnings: Vec<String>,
) -> R<super::RunOutput> {
    let fields = w.fields.clone();
    let crs = w.out_crs.clone();
    let count = w.count;
    let (geometry_type, digest, path) = w.finish()?;
    Ok(super::RunOutput {
        kind: "vector".into(),
        path,
        layer: RESULT_LAYER.into(),
        feature_count: count,
        geometry_type,
        fields,
        crs,
        working_crs: working.def.clone(),
        digest,
        stats,
        warnings,
    })
}

/// Common statistics about the inputs (repairs and skips under the invalid-geometry policy).
pub fn input_stats(layers: &[&Layer]) -> Map<String, Value> {
    let mut m = Map::new();
    let repaired: u64 = layers.iter().map(|l| l.repaired).sum();
    let skipped: u64 = layers.iter().map(|l| l.skipped).sum();
    if repaired > 0 {
        m.insert("inputRepaired".into(), repaired.into());
    }
    if skipped > 0 {
        m.insert("inputSkipped".into(), skipped.into());
    }
    m
}

/// Values of `fields` from `props`, in order.
pub fn values(props: &Map<String, Value>, fields: &[FieldDef]) -> Vec<Value> {
    fields.iter().map(|f| props.get(&f.name).cloned().unwrap_or(Value::Null)).collect()
}

/// Make sure a geometry produced by GEOS is valid before writing it.
pub fn valid_output(g: Geometry) -> R<Geometry> {
    if g.is_valid() {
        return Ok(g);
    }
    geom::repair(&g)
        .map_err(|e| JobError::new("invalid_geometry", format!("a result geometry is invalid: {e:#}")))
}

/// Parts of `g` with exactly dimension `d`.
pub fn parts_of_dim(g: &Geometry, d: u32) -> Option<Geometry> {
    let parts: Vec<Geometry> = geom::explode(g)
        .into_iter()
        .flat_map(|p| geom::explode(&p))
        .filter(|p| geom::dim(p) == d && !p.is_empty())
        .collect();
    match parts.len() {
        0 => None,
        1 => parts.into_iter().next(),
        _ => {
            let kind = match d {
                0 => OGRwkbGeometryType::wkbMultiPoint,
                1 => OGRwkbGeometryType::wkbMultiLineString,
                _ => OGRwkbGeometryType::wkbMultiPolygon,
            };
            let mut m = Geometry::empty(kind).ok()?;
            for p in parts {
                m.add_geometry(p).ok()?;
            }
            Some(m)
        }
    }
}

/// Context for messages when a required result is missing.
pub fn need<T>(v: Option<T>, what: &str) -> R<T> {
    v.ok_or_else(|| JobError::new("internal", format!("{what} failed")))
}
