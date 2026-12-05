//! Point-in-polygon, spatial and attribute joins, nearest neighbour, proximity and centroids.
//!
//! Matching rules (documented in decision 0018):
//! * NULL keys never match in attribute joins; numeric and text keys compare by their text form
//!   with integral numbers written without a fraction (5, 5.0 and "5" match).
//! * A point on a polygon boundary is neither inside nor outside: `options.boundary` decides.
//! * One-to-one spatial joins keep the match with the largest overlap (polygons), the longest
//!   shared length (lines) or the smallest distance (points, `dwithin`), ties by lowest id.
//! * Distances between points are geodesic (WGS 84). Other geometries use the planar distance
//!   in the working CRS (UTM: scale error at most 0.04 %).

use std::{collections::BTreeMap, path::Path};

use gdal::{
    Dataset,
    vector::{Geometry, LayerAccess, OGRwkbGeometryType},
};
use serde_json::{Map, Value, json};
use solvor_gis_engine::geometry::Prepared;

use super::{
    Aggregate, BoundaryPolicy, Cardinality, Ctx, DuplicatePolicy, JobError, JoinPredicate, LayerFile,
    Options, RunOutput, geodesic,
    io::{self, Feat, Layer, R, Working, Writer, err},
    overlay::aggregate,
};
use crate::{
    crs::Transformer,
    geom,
    model::{FieldDef, FieldType},
    probe::{feature_field, layer_fields},
};

fn require_dim(l: &Layer, d: u32, what: &str) -> R<()> {
    match l.dimension() {
        Some(x) if x == d => Ok(()),
        None => Err(JobError::new("invalid_input", format!("{} has no geometries", l.label))),
        _ => Err(JobError::new("invalid_input", format!("{} must contain {what}", l.label))),
    }
}

fn boundary_choice(n: u64) -> JobError {
    JobError::choice(
        "options.boundary",
        format!("{n} point(s) lie exactly on a polygon boundary"),
        &[("include", "Count boundary points as inside"), ("exclude", "Count them as outside")],
    )
}

/// Inside test with the boundary policy: Some(true/false), or None when on the boundary and
/// no policy was given.
fn inside(
    poly: &Geometry,
    pt: &Geometry,
    policy: Option<BoundaryPolicy>,
    on_boundary: &mut u64,
) -> Option<bool> {
    inside_by(|| poly.contains(pt), || poly.intersects(pt), policy, on_boundary)
}

fn inside_by(
    contains: impl FnOnce() -> bool,
    intersects: impl FnOnce() -> bool,
    policy: Option<BoundaryPolicy>,
    on_boundary: &mut u64,
) -> Option<bool> {
    if contains() {
        return Some(true);
    }
    if !intersects() {
        return Some(false);
    }
    *on_boundary += 1;
    policy.map(|p| p == BoundaryPolicy::Include)
}

/// Recognize a single rectangular ring so a point can be tested with exact XY comparisons.
fn rectangle_bounds(g: &Geometry) -> Option<[f64; 4]> {
    if geom::base_type(g) != OGRwkbGeometryType::wkbPolygon || g.geometry_count() != 1 {
        return None;
    }
    let ring = g.get_geometry(0);
    if ring.point_count() != 5 {
        return None;
    }
    let xy = |i| {
        let (x, y, _) = ring.get_point(i);
        (x, y)
    };
    let (x0, y0) = xy(0);
    let (x1, y1) = xy(2);
    if ![x0, y0, x1, y1].into_iter().all(f64::is_finite) || x0 == x1 || y0 == y1 || xy(4) != (x0, y0) {
        return None;
    }
    match (xy(1), xy(3)) {
        (a, b) if (a, b) == ((x1, y0), (x0, y1)) || (a, b) == ((x0, y1), (x1, y0)) => {
            Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
        }
        _ => None,
    }
}

pub fn point_in_polygon(
    points: &LayerFile,
    polygons: &LayerFile,
    summary: bool,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let (w, layers) = io::load_all(&[(points, "points"), (polygons, "polygons")], o, ctx)?;
    let (pts, polys) = (&layers[0], &layers[1]);
    require_dim(pts, 0, "points")?;
    require_dim(polys, 2, "polygons")?;
    let tree = io::index(&polys.feats);
    let prepared: Vec<_> = polys
        .feats
        .iter()
        .map(|feat| feat.geom.as_ref().map(|g| (rectangle_bounds(g), Prepared::new(g))))
        .collect();
    let mut on_boundary = 0u64;
    let mut undecided = 0u64;
    let mut offsets = Vec::with_capacity(pts.feats.len() + 1);
    let mut matches = Vec::new();
    let mut candidates = Vec::new();
    let mut matched = 0u64;
    let mut multi = 0u64;
    offsets.push(0);
    ctx.stage("testing points", Some(pts.feats.len() as u64));
    for (i, p) in pts.feats.iter().enumerate() {
        if i % 500 == 0 {
            ctx.step(i as u64)?;
        }
        let start = matches.len();
        if let Some(g) = &p.geom {
            let xy = (geom::base_type(g) == OGRwkbGeometryType::wkbPoint).then(|| g.get_point(0));
            io::candidates_into(&tree, g, 0.0, &mut candidates);
            for &j in &candidates {
                let (rect, poly) = prepared[j].as_ref().expect("indexed");
                let hit = match (*rect, xy) {
                    (Some([min_x, min_y, max_x, max_y]), Some((x, y, _)))
                        if x.is_finite() && y.is_finite() =>
                    {
                        inside_by(
                            || min_x < x && x < max_x && min_y < y && y < max_y,
                            || min_x <= x && x <= max_x && min_y <= y && y <= max_y,
                            o.boundary,
                            &mut on_boundary,
                        )
                    }
                    _ => inside_by(|| poly.contains(g), || poly.intersects(g), o.boundary, &mut on_boundary),
                };
                match hit {
                    Some(true) => matches.push(j),
                    Some(false) => {}
                    None => undecided += 1,
                }
            }
        }
        let count = matches.len() - start;
        matched += u64::from(count > 0);
        multi += u64::from(count > 1);
        offsets.push(matches.len());
    }
    if undecided > 0 {
        return Err(boundary_choice(undecided));
    }
    let prefix = o.prefix.clone().unwrap_or_else(|| "j_".into());
    let wr = if summary {
        let mut counts = vec![0u64; polys.feats.len()];
        for &j in &matches {
            counts[j] += 1;
        }
        let mut fields = polys.fields.clone();
        fields.push(FieldDef { name: "point_count".into(), ty: FieldType::Integer });
        let mut wr = Writer::create(out, fields, &w, &polys.crs_def, o.grid_m)?;
        for (j, f) in polys.feats.iter().enumerate() {
            let mut v = io::values(&f.props, &polys.fields);
            v.push(json!(counts[j]));
            wr.write(f.geom.as_ref(), &v)?;
        }
        wr
    } else {
        let (mut fields, map) = io::joined_fields(&pts.fields, &polys.fields, &prefix);
        fields.push(FieldDef { name: format!("{prefix}fid"), ty: FieldType::Integer });
        let mut values = Vec::with_capacity(fields.len());
        let mut wr = Writer::create(out, fields, &w, &pts.crs_def, o.grid_m)?;
        for (i, p) in pts.feats.iter().enumerate() {
            values.clear();
            values.extend(pts.fields.iter().map(|f| p.props.get(&f.name).cloned().unwrap_or(Value::Null)));
            let joined = &matches[offsets[i]..offsets[i + 1]];
            if joined.is_empty() {
                values.extend(std::iter::repeat_n(Value::Null, map.len() + 1));
                wr.write(p.geom.as_ref(), &values)?;
            }
            for &j in joined {
                values.extend(
                    map.iter().map(|(src, _)| polys.feats[j].props.get(src).cloned().unwrap_or(Value::Null)),
                );
                values.push(json!(polys.feats[j].fid));
                wr.write(p.geom.as_ref(), &values)?;
                values.truncate(pts.fields.len());
            }
        }
        wr
    };
    let mut stats = io::input_stats(&[pts, polys]);
    stats.insert("points".into(), json!(pts.feats.len()));
    stats.insert("matched".into(), json!(matched));
    stats.insert("unmatched".into(), json!(pts.feats.len() as u64 - matched));
    stats.insert("inSeveralPolygons".into(), json!(multi));
    stats.insert("onBoundary".into(), json!(on_boundary));
    stats.insert("boundaryRule".into(), json!(o.boundary));
    io::vector_output(wr, &w, stats, vec![])
}

pub struct SpatialJoinParams {
    pub predicate: JoinPredicate,
    pub distance_m: Option<f64>,
    pub cardinality: Cardinality,
    pub keep_unmatched: bool,
    pub aggregates: Vec<Aggregate>,
}

/// How strongly a match binds, for one-to-one selection (larger is better).
fn strength(t: &Geometry, j: &Geometry) -> f64 {
    let (dt, dj) = (geom::dim(t), geom::dim(j));
    if dt == 2 && dj == 2 {
        t.intersection(j).map(|x| x.area()).unwrap_or(0.0)
    } else if dt >= 1 && dj >= 1 {
        t.intersection(j).map(|x| x.length()).unwrap_or(0.0)
    } else {
        -geom::distance(t, j)
    }
}

pub fn spatial_join(
    target: &LayerFile,
    join: &LayerFile,
    p: &SpatialJoinParams,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let (w, layers) = io::load_all(&[(target, "target"), (join, "join")], o, ctx)?;
    let (t, j) = (&layers[0], &layers[1]);
    let d = match (p.predicate, p.distance_m) {
        (JoinPredicate::Dwithin, Some(d)) if d.is_finite() && d >= 0.0 => d,
        (JoinPredicate::Dwithin, _) => {
            return Err(JobError::new("invalid_input", "a distance join needs distanceM (metres)"));
        }
        _ => 0.0,
    };
    let tree = io::index(&j.feats);
    let mut on_boundary = 0u64;
    let mut undecided = 0u64;
    let mut matches: Vec<Vec<usize>> = Vec::with_capacity(t.feats.len());
    ctx.stage("joining", Some(t.feats.len() as u64));
    for (i, f) in t.feats.iter().enumerate() {
        if i % 200 == 0 {
            ctx.step(i as u64)?;
        }
        let mut m = Vec::new();
        if let Some(g) = &f.geom {
            for k in io::candidates(&tree, g, d) {
                let gj = j.feats[k].geom.as_ref().expect("indexed");
                let hit = match p.predicate {
                    JoinPredicate::Intersects => Some(g.intersects(gj)),
                    JoinPredicate::Dwithin => Some(geom::distance(g, gj) <= d),
                    JoinPredicate::Within if geom::dim(g) == 0 && geom::dim(gj) == 2 => {
                        inside(gj, g, o.boundary, &mut on_boundary)
                    }
                    JoinPredicate::Within => Some(g.within(gj)),
                    JoinPredicate::Contains if geom::dim(gj) == 0 && geom::dim(g) == 2 => {
                        inside(g, gj, o.boundary, &mut on_boundary)
                    }
                    JoinPredicate::Contains => Some(g.contains(gj)),
                };
                match hit {
                    Some(true) => m.push(k),
                    Some(false) => {}
                    None => undecided += 1,
                }
            }
        }
        matches.push(m);
    }
    if undecided > 0 {
        return Err(boundary_choice(undecided));
    }
    let prefix = o.prefix.clone().unwrap_or_else(|| "j_".into());
    let matched = matches.iter().filter(|m| !m.is_empty()).count() as u64;
    let multi = matches.iter().filter(|m| m.len() > 1).count() as u64;
    let mut rows_out = 0u64;
    let wr = match p.cardinality {
        Cardinality::Summary => {
            let mut fields = t.fields.clone();
            fields.push(FieldDef { name: "join_count".into(), ty: FieldType::Integer });
            let mut names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
            for a in &p.aggregates {
                let name = match &a.field {
                    Some(f) => format!("{prefix}{}_{f}", format!("{:?}", a.func).to_lowercase()),
                    None => format!("{prefix}count"),
                };
                let ty = match (a.func, &a.field) {
                    (super::AggFn::Count, _) => FieldType::Integer,
                    (super::AggFn::Sum | super::AggFn::Mean, _) => FieldType::Real,
                    (_, Some(f)) => {
                        j.fields.iter().find(|x| &x.name == f).map(|x| x.ty).ok_or_else(|| {
                            JobError::new("invalid_input", format!("unknown field \"{f}\" in {}", j.label))
                        })?
                    }
                    (_, None) => return Err(JobError::new("invalid_input", "this aggregate needs a field")),
                };
                names.push(name.clone());
                fields.push(FieldDef { name, ty });
            }
            let mut wr = Writer::create(out, fields, &w, &t.crs_def, o.grid_m)?;
            for (i, f) in t.feats.iter().enumerate() {
                if matches[i].is_empty() && !p.keep_unmatched {
                    continue;
                }
                let rows: Vec<&Map<String, Value>> = matches[i].iter().map(|&k| &j.feats[k].props).collect();
                let mut v = io::values(&f.props, &t.fields);
                v.push(json!(rows.len()));
                v.extend(p.aggregates.iter().map(|a| aggregate(a, &rows)));
                wr.write(f.geom.as_ref(), &v)?;
                rows_out += 1;
            }
            wr
        }
        Cardinality::OneToOne | Cardinality::OneToMany => {
            let (fields, map) = io::joined_fields(&t.fields, &j.fields, &prefix);
            let mut wr = Writer::create(out, fields, &w, &t.crs_def, o.grid_m)?;
            for (i, f) in t.feats.iter().enumerate() {
                let base = io::values(&f.props, &t.fields);
                let mut chosen: Vec<usize> = matches[i].clone();
                if p.cardinality == Cardinality::OneToOne && chosen.len() > 1 {
                    let g = f.geom.as_ref().expect("matched features have geometry");
                    let mut best = (f64::NEG_INFINITY, usize::MAX);
                    for &k in &chosen {
                        let s = strength(g, j.feats[k].geom.as_ref().expect("indexed"));
                        if s > best.0
                            || (s == best.0
                                && j.feats[k].fid < j.feats.get(best.1).map(|x| x.fid).unwrap_or(i64::MAX))
                        {
                            best = (s, k);
                        }
                    }
                    chosen = vec![best.1];
                }
                if chosen.is_empty() {
                    if p.keep_unmatched {
                        let mut v = base.clone();
                        v.extend(std::iter::repeat_n(Value::Null, map.len()));
                        wr.write(f.geom.as_ref(), &v)?;
                        rows_out += 1;
                    }
                    continue;
                }
                for k in chosen {
                    let mut v = base.clone();
                    v.extend(
                        map.iter().map(|(src, _)| j.feats[k].props.get(src).cloned().unwrap_or(Value::Null)),
                    );
                    wr.write(f.geom.as_ref(), &v)?;
                    rows_out += 1;
                }
            }
            wr
        }
    };
    let mut stats = io::input_stats(&[t, j]);
    stats.insert("targets".into(), json!(t.feats.len()));
    stats.insert("matched".into(), json!(matched));
    stats.insert("unmatched".into(), json!(t.feats.len() as u64 - matched));
    stats.insert("multiMatched".into(), json!(multi));
    stats.insert("rows".into(), json!(rows_out));
    stats.insert("cardinality".into(), json!(p.cardinality));
    if on_boundary > 0 {
        stats.insert("onBoundary".into(), json!(on_boundary));
    }
    io::vector_output(wr, &w, stats, vec![])
}

/// Text form of a join key; None for NULL (never matches).
pub fn key_of(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Number(n) => Some(match n.as_f64() {
            Some(x) if x.fract() == 0.0 && x.abs() < 9.0e15 => format!("{}", x as i64),
            _ => n.to_string(),
        }),
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        other => Some(other.to_string()),
    }
}

/// Rows of a (possibly non-spatial) layer: fid and attributes only.
/// Fields and (fid, attributes) rows of a table.
type Table = (Vec<FieldDef>, Vec<(i64, Map<String, Value>)>);

fn read_table(file: &LayerFile) -> R<Table> {
    let ds = Dataset::open(&file.path)
        .map_err(|e| JobError::new("missing_resource", format!("{}: {e}", file.label)))?;
    let mut layer = ds.layer_by_name(&file.layer).map_err(err)?;
    let (names, types) = layer_fields(&layer);
    let fields: Vec<FieldDef> =
        names.iter().cloned().zip(types.iter().copied()).map(|(name, ty)| FieldDef { name, ty }).collect();
    let mut rows = Vec::new();
    for (n, f) in layer.features().enumerate() {
        let mut props = Map::new();
        for (i, fd) in fields.iter().enumerate() {
            props.insert(fd.name.clone(), feature_field(&f, i, fd.ty));
        }
        rows.push((f.fid().map(|v| v as i64).unwrap_or(n as i64 + 1), props));
    }
    rows.sort_by_key(|r| r.0);
    Ok((fields, rows))
}

#[allow(clippy::too_many_arguments)]
pub fn attribute_join(
    target: &LayerFile,
    join: &LayerFile,
    target_key: &str,
    join_key: &str,
    keep_unmatched: bool,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let (w, layers) = io::load_all(&[(target, "target")], o, ctx)?;
    let t = &layers[0];
    let (jfields, jrows) = read_table(join)?;
    if t.fields.iter().all(|f| f.name != target_key) {
        return Err(JobError::new("invalid_input", format!("{} has no field \"{target_key}\"", t.label)));
    }
    if jfields.iter().all(|f| f.name != join_key) {
        return Err(JobError::new("invalid_input", format!("{} has no field \"{join_key}\"", join.label)));
    }
    let mut by_key: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut null_keys = 0u64;
    for (i, (_, props)) in jrows.iter().enumerate() {
        match key_of(props.get(join_key).unwrap_or(&Value::Null)) {
            Some(k) => by_key.entry(k).or_default().push(i),
            None => null_keys += 1,
        }
    }
    let dup_keys = by_key.values().filter(|v| v.len() > 1).count() as u64;
    // Only duplicates a target actually meets change the result.
    let hits_dup = t.feats.iter().any(|f| {
        key_of(f.props.get(target_key).unwrap_or(&Value::Null))
            .and_then(|k| by_key.get(&k))
            .is_some_and(|v| v.len() > 1)
    });
    if hits_dup {
        match o.duplicates {
            None => {
                return Err(JobError::choice(
                    "options.duplicates",
                    format!("{dup_keys} key value(s) occur more than once in {}", join.label),
                    &[
                        ("first", "Use the first row (lowest id)"),
                        ("all", "One output row per match"),
                        ("fail", "Stop"),
                    ],
                ));
            }
            Some(DuplicatePolicy::Fail) => {
                return Err(JobError::new(
                    "invalid_input",
                    format!("{dup_keys} key value(s) occur more than once in {}", join.label),
                )
                .action("Make the join key unique or choose 'first' or 'all' for duplicates."));
            }
            _ => {}
        }
    }
    let prefix = o.prefix.clone().unwrap_or_else(|| "j_".into());
    let (fields, map) = io::joined_fields(&t.fields, &jfields, &prefix);
    let mut wr = Writer::create(out, fields, &w, &t.crs_def, o.grid_m)?;
    let (mut matched, mut target_nulls, mut rows_out) = (0u64, 0u64, 0u64);
    ctx.stage("joining", Some(t.feats.len() as u64));
    for (i, f) in t.feats.iter().enumerate() {
        if i % 1000 == 0 {
            ctx.step(i as u64)?;
        }
        let base = io::values(&f.props, &t.fields);
        let key = key_of(f.props.get(target_key).unwrap_or(&Value::Null));
        if key.is_none() {
            target_nulls += 1;
        }
        let hits: Vec<usize> = match key.and_then(|k| by_key.get(&k)) {
            Some(v) if o.duplicates == Some(DuplicatePolicy::All) => v.clone(),
            Some(v) => vec![v[0]],
            None => vec![],
        };
        if hits.is_empty() {
            if keep_unmatched {
                let mut v = base.clone();
                v.extend(std::iter::repeat_n(Value::Null, map.len()));
                wr.write(f.geom.as_ref(), &v)?;
                rows_out += 1;
            }
            continue;
        }
        matched += 1;
        for k in hits {
            let mut v = base.clone();
            v.extend(map.iter().map(|(src, _)| jrows[k].1.get(src).cloned().unwrap_or(Value::Null)));
            wr.write(f.geom.as_ref(), &v)?;
            rows_out += 1;
        }
    }
    let mut stats = io::input_stats(&[t]);
    stats.insert("targets".into(), json!(t.feats.len()));
    stats.insert("matched".into(), json!(matched));
    stats.insert("unmatched".into(), json!(t.feats.len() as u64 - matched));
    stats.insert("rows".into(), json!(rows_out));
    stats.insert("duplicateKeys".into(), json!(dup_keys));
    stats.insert("nullJoinKeys".into(), json!(null_keys));
    stats.insert("nullTargetKeys".into(), json!(target_nulls));
    io::vector_output(wr, &w, stats, vec![])
}

/// Exact distance in metres between two features in the working CRS.
struct Metric {
    to_geo: Transformer,
    margin: f64,
}

impl Metric {
    fn new(w: &Working) -> R<Self> {
        Ok(Self {
            to_geo: Transformer::new(&w.def, "EPSG:4326", Some(w.aoi)).map_err(err)?,
            margin: w.scale_margin(),
        })
    }
    fn lonlat(&self, g: &Geometry) -> R<(f64, f64)> {
        let (x, y, _) = g.get_point(0);
        self.to_geo.point(x, y).map_err(err)
    }
    /// Geodesic between points, planar (working CRS) otherwise. Returns (metres, is_geodesic).
    fn distance(&self, a: &Geometry, b: &Geometry) -> R<(f64, bool)> {
        if geom::base_type(a) == gdal::vector::OGRwkbGeometryType::wkbPoint
            && geom::base_type(b) == gdal::vector::OGRwkbGeometryType::wkbPoint
        {
            let (x1, y1) = self.lonlat(a)?;
            let (x2, y2) = self.lonlat(b)?;
            Ok((geodesic::distance_m(x1, y1, x2, y2), true))
        } else {
            Ok((geom::distance(a, b), false))
        }
    }
}

/// The `k` nearest features of `near` to `g` (exact distance), within `max` metres.
fn k_nearest(
    m: &Metric,
    tree: &rstar::RTree<io::Indexed>,
    near: &[Feat],
    g: &Geometry,
    k: usize,
    max: Option<f64>,
    geodesic_hits: &mut u64,
) -> R<Vec<(usize, f64)>> {
    if tree.size() == 0 {
        return Ok(vec![]);
    }
    let mut r = 50.0f64;
    loop {
        let grow = match max {
            Some(mx) => r.min(mx * m.margin),
            None => r,
        };
        let mut found: Vec<(usize, f64)> = Vec::new();
        for c in io::candidates(tree, g, grow) {
            let (d, geo) = m.distance(g, near[c].geom.as_ref().expect("indexed"))?;
            if geo {
                *geodesic_hits += 1;
            }
            if max.is_none_or(|mx| d <= mx) {
                found.push((c, d));
            }
        }
        found.sort_by(|a, b| a.1.total_cmp(&b.1).then(near[a.0].fid.cmp(&near[b.0].fid)));
        // Everything outside the searched envelope is farther than grow / margin.
        let complete = found.len() >= k && found[k - 1].1 <= grow / m.margin;
        let exhausted =
            max.is_some_and(|mx| grow >= mx * m.margin) || found.len() == tree.size() || r > 4.0e7;
        if complete || exhausted {
            found.truncate(k);
            return Ok(found);
        }
        r *= 4.0;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn nearest(
    input: &LayerFile,
    near: &LayerFile,
    k: usize,
    max: Option<f64>,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if k == 0 || k > 100 {
        return Err(JobError::new("invalid_input", "k must be between 1 and 100"));
    }
    let (w, layers) = io::load_all(&[(input, "input"), (near, "near")], o, ctx)?;
    let (a, b) = (&layers[0], &layers[1]);
    let m = Metric::new(&w)?;
    let tree = io::index(&b.feats);
    let prefix = o.prefix.clone().unwrap_or_else(|| "j_".into());
    let (mut fields, map) = io::joined_fields(&a.fields, &b.fields, &prefix);
    fields.push(FieldDef { name: "rank".into(), ty: FieldType::Integer });
    fields.push(FieldDef { name: "distance_m".into(), ty: FieldType::Real });
    let mut wr = Writer::create(out, fields, &w, &a.crs_def, o.grid_m)?;
    let (mut geo, mut none) = (0u64, 0u64);
    ctx.stage("finding nearest", Some(a.feats.len() as u64));
    for (i, f) in a.feats.iter().enumerate() {
        if i % 200 == 0 {
            ctx.step(i as u64)?;
        }
        let base = io::values(&f.props, &a.fields);
        let hits = match &f.geom {
            Some(g) => k_nearest(&m, &tree, &b.feats, g, k, max, &mut geo)?,
            None => vec![],
        };
        if hits.is_empty() {
            none += 1;
            let mut v = base.clone();
            v.extend(std::iter::repeat_n(Value::Null, map.len() + 2));
            wr.write(f.geom.as_ref(), &v)?;
        }
        for (rank, (j, d)) in hits.into_iter().enumerate() {
            let mut v = base.clone();
            v.extend(map.iter().map(|(src, _)| b.feats[j].props.get(src).cloned().unwrap_or(Value::Null)));
            v.push(json!(rank + 1));
            v.push(json!((d * 1000.0).round() / 1000.0));
            wr.write(f.geom.as_ref(), &v)?;
        }
    }
    let mut stats = io::input_stats(&[a, b]);
    stats.insert("inputs".into(), json!(a.feats.len()));
    stats.insert("withoutNeighbour".into(), json!(none));
    stats.insert(
        "distanceMethod".into(),
        json!(if geo > 0 { "geodesic between points (WGS 84)" } else { "planar in the working CRS" }),
    );
    io::vector_output(wr, &w, stats, vec![])
}

pub fn proximity(
    input: &LayerFile,
    near: &LayerFile,
    distance_m: f64,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if !(distance_m.is_finite() && distance_m > 0.0) {
        return Err(JobError::new("invalid_input", "the distance must be a positive number of metres"));
    }
    let (w, layers) = io::load_all(&[(input, "input"), (near, "near")], o, ctx)?;
    let (a, b) = (&layers[0], &layers[1]);
    let m = Metric::new(&w)?;
    let tree = io::index(&b.feats);
    let mut fields = a.fields.clone();
    fields.push(FieldDef { name: "near_count".into(), ty: FieldType::Integer });
    fields.push(FieldDef { name: "nearest_m".into(), ty: FieldType::Real });
    let mut wr = Writer::create(out, fields, &w, &a.crs_def, o.grid_m)?;
    let mut geo = 0u64;
    ctx.stage("measuring proximity", Some(a.feats.len() as u64));
    for (i, f) in a.feats.iter().enumerate() {
        if i % 200 == 0 {
            ctx.step(i as u64)?;
        }
        let mut v = io::values(&f.props, &a.fields);
        match &f.geom {
            Some(g) => {
                let mut count = 0u64;
                for c in io::candidates(&tree, g, distance_m * m.margin) {
                    let (d, gd) = m.distance(g, b.feats[c].geom.as_ref().expect("indexed"))?;
                    geo += gd as u64;
                    if d <= distance_m {
                        count += 1;
                    }
                }
                let nearest = k_nearest(&m, &tree, &b.feats, g, 1, None, &mut geo)?;
                v.push(json!(count));
                v.push(
                    nearest.first().map(|(_, d)| json!((d * 1000.0).round() / 1000.0)).unwrap_or(Value::Null),
                );
            }
            None => v.extend([Value::Null, Value::Null]),
        }
        wr.write(f.geom.as_ref(), &v)?;
    }
    let mut stats = io::input_stats(&[a, b]);
    stats.insert("distanceM".into(), json!(distance_m));
    stats.insert(
        "distanceMethod".into(),
        json!(if geo > 0 { "geodesic between points (WGS 84)" } else { "planar in the working CRS" }),
    );
    io::vector_output(wr, &w, stats, vec![])
}

pub fn centroids(input: &LayerFile, inside: bool, o: &Options, out: &Path, ctx: &mut Ctx) -> R<RunOutput> {
    let (w, layers) = io::load_all(&[(input, "input")], o, ctx)?;
    let l = &layers[0];
    let mut wr = Writer::create(out, l.fields.clone(), &w, &l.crs_def, o.grid_m)?;
    ctx.stage("computing centroids", Some(l.feats.len() as u64));
    for (i, f) in l.feats.iter().enumerate() {
        if i % 500 == 0 {
            ctx.step(i as u64)?;
        }
        let c = match &f.geom {
            Some(g) if inside => Some(geom::point_on_surface(g).map_err(err)?),
            Some(g) => Some(geom::centroid(g).map_err(err)?),
            None => None,
        };
        wr.write(c.as_ref(), &io::values(&f.props, &l.fields))?;
    }
    let mut stats = io::input_stats(&[l]);
    stats.insert(
        "method".into(),
        json!(if inside { "point on surface" } else { "area/length-weighted centroid in the working CRS" }),
    );
    io::vector_output(wr, &w, stats, vec![])
}
