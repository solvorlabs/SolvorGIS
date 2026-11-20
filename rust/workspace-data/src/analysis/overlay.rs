//! Buffer, dissolve, clip, intersection, difference and polygon overlay.

use std::{collections::BTreeMap, path::Path};

use gdal::vector::Geometry;
use serde_json::{Map, Value, json};

use super::{
    AggFn, Aggregate, CollapsePolicy, Ctx, JobError, LayerFile, Options, OverlayMode, RunOutput,
    io::{self, Feat, Layer, R, Writer, err},
};
use crate::{
    geom,
    model::{FieldDef, FieldType},
};

/// Subdivision threshold for large polygons used as clip / overlay geometry.
const MAX_PIECE_VERTICES: usize = 256;

/// Collapse bookkeeping: lower-dimensional pieces met while computing results.
#[derive(Default)]
struct Collapse {
    count: u64,
}

impl Collapse {
    /// Keep the parts of `g` that the policy allows; `expected` is the result dimension.
    fn apply(&mut self, g: Geometry, expected: u32, policy: Option<CollapsePolicy>) -> R<Option<Geometry>> {
        if g.is_empty() {
            return Ok(None);
        }
        let full = io::parts_of_dim(&g, expected);
        let lower = geom::explode(&g)
            .into_iter()
            .flat_map(|p| geom::explode(&p))
            .any(|p| geom::dim(&p) < expected && !p.is_empty());
        if !lower {
            return Ok(full.or(Some(g)));
        }
        self.count += 1;
        match policy {
            None => Err(JobError::choice(
                "options.collapse",
                "some results are of a lower dimension than the inputs (for example polygons that only touch along an edge)",
                &[("drop", "Drop the lower-dimension pieces"), ("keep", "Keep them (mixed geometry types)")],
            )),
            Some(CollapsePolicy::Drop) => Ok(full),
            Some(CollapsePolicy::Keep) => Ok(Some(g)),
        }
    }
}

fn stats_with(layers: &[&Layer], extra: Value) -> Map<String, Value> {
    let mut m = io::input_stats(layers);
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            if !(v.is_number() && v.as_u64() == Some(0)) {
                m.insert(k.clone(), v.clone());
            }
        }
    }
    m
}

pub fn buffer(
    input: &LayerFile,
    distance_m: f64,
    segments: u32,
    dissolve: bool,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if !distance_m.is_finite() || distance_m == 0.0 || distance_m.abs() > 1.0e6 {
        return Err(JobError::new(
            "invalid_input",
            "the buffer distance must be a non-zero number of metres (at most 1 000 km)",
        ));
    }
    let (w, layers) = io::load_all(&[(input, "input")], o, ctx)?;
    let l = &layers[0];
    if distance_m < 0.0 && l.dimension().unwrap_or(0) < 2 {
        return Err(JobError::new("invalid_input", "a negative buffer only applies to polygons"));
    }
    let segs = segments.clamp(1, 90);
    ctx.stage("buffering", Some(l.feats.len() as u64));
    let mut buffers: Vec<(usize, Geometry)> = Vec::new();
    for (i, f) in l.feats.iter().enumerate() {
        if i % 200 == 0 {
            ctx.step(i as u64)?;
        }
        if let Some(g) = &f.geom {
            let b = g.buffer(distance_m, segs).map_err(err)?;
            if !b.is_empty() {
                buffers.push((i, b));
            }
        }
    }
    let mut wr;
    if dissolve {
        ctx.stage("dissolving", None);
        let refs: Vec<&Geometry> = buffers.iter().map(|(_, g)| g).collect();
        wr = Writer::create(
            out,
            vec![FieldDef { name: "count".into(), ty: FieldType::Integer }],
            &w,
            &l.crs_def,
            o.grid_m,
        )?;
        if let Some(u) = geom::union_all(&refs).map_err(err)? {
            wr.write(Some(&io::valid_output(u)?), &[json!(buffers.len())])?;
        }
    } else {
        wr = Writer::create(out, l.fields.clone(), &w, &l.crs_def, o.grid_m)?;
        for (i, b) in &buffers {
            wr.write(Some(&io::valid_output(b.clone())?), &io::values(&l.feats[*i].props, &l.fields))?;
        }
    }
    let stats =
        stats_with(&[l], json!({"inputFeatures": l.feats.len(), "distanceM": distance_m, "segments": segs}));
    io::vector_output(wr, &w, stats, vec![])
}

fn agg_field(a: &Aggregate, fields: &[FieldDef]) -> R<FieldDef> {
    let name = match (&a.field, a.func) {
        (_, AggFn::Count) => "count".to_string(),
        (Some(f), func) => format!("{}_{f}", format!("{func:?}").to_lowercase()),
        (None, _) => return Err(JobError::new("invalid_input", "this aggregate needs a field")),
    };
    let src_ty = match &a.field {
        Some(f) => fields
            .iter()
            .find(|x| &x.name == f)
            .map(|x| x.ty)
            .ok_or_else(|| JobError::new("invalid_input", format!("unknown field \"{f}\"")))?,
        None => FieldType::Integer,
    };
    let ty = match a.func {
        AggFn::Count => FieldType::Integer,
        AggFn::Sum | AggFn::Mean => {
            if !matches!(src_ty, FieldType::Integer | FieldType::Real) {
                return Err(JobError::new("invalid_input", format!("{name}: the field must be numeric")));
            }
            FieldType::Real
        }
        AggFn::Min | AggFn::Max | AggFn::First => src_ty,
    };
    Ok(FieldDef { name, ty })
}

/// Aggregate values of a group (rows in input order). NULLs are ignored; counts count rows.
pub fn aggregate(a: &Aggregate, rows: &[&Map<String, Value>]) -> Value {
    let vals: Vec<&Value> = match &a.field {
        Some(f) => rows.iter().filter_map(|r| r.get(f)).filter(|v| !v.is_null()).collect(),
        None => vec![],
    };
    let nums = || vals.iter().filter_map(|v| v.as_f64());
    match a.func {
        AggFn::Count => json!(rows.len()),
        AggFn::Sum => json!(nums().sum::<f64>()),
        AggFn::Mean => {
            let n: Vec<f64> = nums().collect();
            if n.is_empty() { Value::Null } else { json!(n.iter().sum::<f64>() / n.len() as f64) }
        }
        AggFn::Min | AggFn::Max => {
            let mut best: Option<&Value> = None;
            for v in &vals {
                let better = match best {
                    None => true,
                    Some(b) => {
                        let ord = match (v.as_f64(), b.as_f64()) {
                            (Some(x), Some(y)) => x.partial_cmp(&y),
                            _ => Some(v.to_string().cmp(&b.to_string())),
                        };
                        matches!(
                            (a.func, ord),
                            (AggFn::Min, Some(std::cmp::Ordering::Less))
                                | (AggFn::Max, Some(std::cmp::Ordering::Greater))
                        )
                    }
                };
                if better {
                    best = Some(v);
                }
            }
            best.cloned().unwrap_or(Value::Null)
        }
        AggFn::First => vals.first().cloned().cloned().unwrap_or(Value::Null),
    }
}

pub fn dissolve(
    input: &LayerFile,
    by: &[String],
    aggs: &[Aggregate],
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let (w, layers) = io::load_all(&[(input, "input")], o, ctx)?;
    let l = &layers[0];
    let mut fields = Vec::new();
    for b in by {
        fields.push(l.fields.iter().find(|f| &f.name == b).cloned().ok_or_else(|| {
            JobError::new("invalid_input", format!("unknown field \"{b}\" in {}", l.label))
        })?);
    }
    let agg_defs: Vec<FieldDef> = aggs.iter().map(|a| agg_field(a, &l.fields)).collect::<R<_>>()?;
    let count_needed = !aggs.iter().any(|a| a.func == AggFn::Count);
    if count_needed {
        fields.push(FieldDef { name: "count".into(), ty: FieldType::Integer });
    }
    fields.extend(agg_defs);
    // Group key: JSON of the by-values (NULL is its own group).
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, f) in l.feats.iter().enumerate() {
        let key = serde_json::to_string(
            &by.iter().map(|b| f.props.get(b).cloned().unwrap_or(Value::Null)).collect::<Vec<_>>(),
        )
        .unwrap_or_default();
        groups.entry(key).or_default().push(i);
    }
    ctx.stage("dissolving", Some(groups.len() as u64));
    let mut wr = Writer::create(out, fields, &w, &l.crs_def, o.grid_m)?;
    for (n, idx) in groups.values().enumerate() {
        ctx.step(n as u64)?;
        let geoms: Vec<&Geometry> = idx.iter().filter_map(|&i| l.feats[i].geom.as_ref()).collect();
        let u = geom::union_all(&geoms).map_err(err)?;
        let rows: Vec<&Map<String, Value>> = idx.iter().map(|&i| &l.feats[i].props).collect();
        let mut vals: Vec<Value> =
            by.iter().map(|b| rows[0].get(b).cloned().unwrap_or(Value::Null)).collect();
        if count_needed {
            vals.push(json!(idx.len()));
        }
        vals.extend(aggs.iter().map(|a| aggregate(a, &rows)));
        wr.write(u.map(io::valid_output).transpose()?.as_ref(), &vals)?;
    }
    let stats = stats_with(&[l], json!({"groups": groups.len(), "inputFeatures": l.feats.len()}));
    io::vector_output(wr, &w, stats, vec![])
}

/// Polygon pieces of a layer (large polygons subdivided), indexed, with the owning feature.
struct Pieces {
    geoms: Vec<Geometry>,
    owner: Vec<usize>,
    tree: rstar::RTree<io::Indexed>,
}

fn pieces(feats: &[Feat]) -> R<Pieces> {
    let (mut geoms, mut owner) = (Vec::new(), Vec::new());
    for (i, f) in feats.iter().enumerate() {
        let Some(g) = &f.geom else { continue };
        let parts = if geom::dim(g) == 2 {
            geom::subdivide(g, MAX_PIECE_VERTICES).map_err(err)?
        } else {
            vec![g.clone()]
        };
        for p in parts {
            geoms.push(p);
            owner.push(i);
        }
    }
    let shells: Vec<Feat> =
        geoms.iter().map(|g| Feat { fid: 0, geom: Some(g.clone()), props: Map::new() }).collect();
    let tree = io::index(&shells);
    Ok(Pieces { geoms, owner, tree })
}

impl Pieces {
    /// Union of the pieces touching `g` (None: nothing near), plus the owners involved.
    fn near(&self, g: &Geometry) -> R<(Option<Geometry>, Vec<usize>)> {
        let c = io::candidates(&self.tree, g, 0.0);
        let hits: Vec<usize> = c.into_iter().filter(|&i| self.geoms[i].intersects(g)).collect();
        let mut owners: Vec<usize> = hits.iter().map(|&i| self.owner[i]).collect();
        owners.sort_unstable();
        owners.dedup();
        // Fast path: one piece containing the whole geometry.
        if let Some(&i) = hits.iter().find(|&&i| self.geoms[i].contains(g)) {
            return Ok((Some(self.geoms[i].clone()), owners));
        }
        let refs: Vec<&Geometry> = hits.iter().map(|&i| &self.geoms[i]).collect();
        Ok((geom::union_all(&refs).map_err(err)?, owners))
    }
}

pub fn clip(input: &LayerFile, clip: &LayerFile, o: &Options, out: &Path, ctx: &mut Ctx) -> R<RunOutput> {
    let (w, layers) = io::load_all(&[(input, "input"), (clip, "clip")], o, ctx)?;
    let (a, c) = (&layers[0], &layers[1]);
    if c.dimension() != Some(2) {
        return Err(JobError::new(
            "invalid_input",
            format!("the clip layer {} must contain polygons", c.label),
        ));
    }
    let p = pieces(&c.feats)?;
    let mut wr = Writer::create(out, a.fields.clone(), &w, &a.crs_def, o.grid_m)?;
    let mut collapse = Collapse::default();
    let (mut whole, mut cut, mut outside) = (0u64, 0u64, 0u64);
    ctx.stage("clipping", Some(a.feats.len() as u64));
    for (i, f) in a.feats.iter().enumerate() {
        if i % 100 == 0 {
            ctx.step(i as u64)?;
        }
        let Some(g) = &f.geom else { continue };
        let (local, _) = p.near(g)?;
        let Some(local) = local else {
            outside += 1;
            continue;
        };
        let r = if local.contains(g) {
            whole += 1;
            Some(g.clone())
        } else {
            match g.intersection(&local) {
                Some(x) if !x.is_empty() => {
                    cut += 1;
                    collapse.apply(x, geom::dim(g), o.collapse)?
                }
                _ => {
                    outside += 1;
                    None
                }
            }
        };
        if let Some(r) = r {
            wr.write(Some(&io::valid_output(r)?), &io::values(&f.props, &a.fields))?;
        }
    }
    let stats = stats_with(
        &[a, c],
        json!({"inside": whole, "cut": cut, "outside": outside, "collapsed": collapse.count, "clipPieces": p.geoms.len()}),
    );
    io::vector_output(wr, &w, stats, vec![])
}

#[derive(Debug, Clone, Copy)]
pub enum Op {
    Intersection,
    Difference,
    Mode(OverlayMode),
}

pub fn overlay(
    input: &LayerFile,
    other: &LayerFile,
    op: Op,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let (w, layers) = io::load_all(&[(input, "input"), (other, "overlay")], o, ctx)?;
    let (a, b) = (&layers[0], &layers[1]);
    let prefix = o.prefix.clone().unwrap_or_else(|| "j_".into());
    let with_b = !matches!(op, Op::Difference | Op::Mode(OverlayMode::SymmetricDifference));
    let (fields, bmap) = if with_b || matches!(op, Op::Mode(_)) {
        io::joined_fields(&a.fields, &b.fields, &prefix)
    } else {
        (a.fields.clone(), vec![])
    };
    let mut wr = Writer::create(out, fields, &w, &a.crs_def, o.grid_m)?;
    let tree_b = io::index(&b.feats);
    let mut collapse = Collapse::default();
    let (mut pairs, mut rest_a, mut rest_b) = (0u64, 0u64, 0u64);
    let row = |pa: Option<&Map<String, Value>>, pb: Option<&Map<String, Value>>| -> Vec<Value> {
        let mut v: Vec<Value> = a
            .fields
            .iter()
            .map(|f| pa.and_then(|p| p.get(&f.name)).cloned().unwrap_or(Value::Null))
            .collect();
        if !bmap.is_empty() {
            v.extend(bmap.iter().map(|(src, _)| pb.and_then(|p| p.get(src)).cloned().unwrap_or(Value::Null)));
        }
        v
    };
    let do_inter =
        matches!(op, Op::Intersection | Op::Mode(OverlayMode::Union) | Op::Mode(OverlayMode::Identity));
    let do_a_rest = matches!(op, Op::Difference | Op::Mode(_));
    let do_b_rest = matches!(op, Op::Mode(OverlayMode::Union) | Op::Mode(OverlayMode::SymmetricDifference));
    ctx.stage("overlaying", Some((a.feats.len() + if do_b_rest { b.feats.len() } else { 0 }) as u64));
    for (i, fa) in a.feats.iter().enumerate() {
        if i % 100 == 0 {
            ctx.step(i as u64)?;
        }
        let Some(ga) = &fa.geom else { continue };
        let hits: Vec<usize> = io::candidates(&tree_b, ga, 0.0)
            .into_iter()
            .filter(|&j| b.feats[j].geom.as_ref().is_some_and(|gb| gb.intersects(ga)))
            .collect();
        if do_inter {
            for &j in &hits {
                let gb = b.feats[j].geom.as_ref().expect("candidate has geometry");
                if let Some(x) = ga.intersection(gb)
                    && let Some(x) = collapse.apply(x, geom::dim(ga).min(geom::dim(gb)), o.collapse)?
                {
                    pairs += 1;
                    wr.write(Some(&io::valid_output(x)?), &row(Some(&fa.props), Some(&b.feats[j].props)))?;
                }
            }
        }
        if do_a_rest {
            let refs: Vec<&Geometry> = hits.iter().filter_map(|&j| b.feats[j].geom.as_ref()).collect();
            let rest = match geom::union_all(&refs).map_err(err)? {
                Some(u) => ga.difference(&u),
                None => Some(ga.clone()),
            };
            if let Some(x) = rest
                && let Some(x) = collapse.apply(x, geom::dim(ga), o.collapse)?
            {
                rest_a += 1;
                wr.write(Some(&io::valid_output(x)?), &row(Some(&fa.props), None))?;
            }
        }
    }
    if do_b_rest {
        let tree_a = io::index(&a.feats);
        for (j, fb) in b.feats.iter().enumerate() {
            if j % 100 == 0 {
                ctx.step((a.feats.len() + j) as u64)?;
            }
            let Some(gb) = &fb.geom else { continue };
            let refs: Vec<&Geometry> = io::candidates(&tree_a, gb, 0.0)
                .into_iter()
                .filter_map(|i| a.feats[i].geom.as_ref())
                .filter(|ga| ga.intersects(gb))
                .collect();
            let rest = match geom::union_all(&refs).map_err(err)? {
                Some(u) => gb.difference(&u),
                None => Some(gb.clone()),
            };
            if let Some(x) = rest
                && let Some(x) = collapse.apply(x, geom::dim(gb), o.collapse)?
            {
                rest_b += 1;
                wr.write(Some(&io::valid_output(x)?), &row(None, Some(&fb.props)))?;
            }
        }
    }
    let stats = stats_with(
        &[a, b],
        json!({"overlapPieces": pairs, "inputOnlyPieces": rest_a, "overlayOnlyPieces": rest_b, "collapsed": collapse.count}),
    );
    io::vector_output(wr, &w, stats, vec![])
}
