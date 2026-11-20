//! DBSCAN clustering, partitioned into tiles with an `eps` halo and reconciled globally.
//!
//! Each tile computes exact neighbourhoods for its own points (the halo holds every neighbour
//! within `eps`), so core flags are exact. Core points within `eps` of each other are joined in
//! a global union-find, which removes tile borders. A border point joins the cluster of its
//! lowest-id core neighbour, and clusters are numbered by their lowest-id point. The result does
//! not depend on the tiling or on input order.

use std::path::Path;

use rstar::{RTree, primitives::GeomWithData};
use serde_json::json;

use super::{
    Ctx, JobError, LayerFile, Options, RunOutput,
    io::{self, R, Writer, err},
};
use crate::{
    geom,
    model::{FieldDef, FieldType},
};

struct Dsu(Vec<usize>);

impl Dsu {
    fn find(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            // Keep the smaller index as root: deterministic cluster representatives.
            let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
            self.0[hi] = lo;
        }
    }
}

/// Labels for points (index order): cluster number (1…, or -1 for noise) and core flag.
pub fn dbscan_points(
    pts: &[[f64; 2]],
    eps: f64,
    min_points: usize,
    tile: Option<f64>,
    ctx: &mut Ctx,
) -> R<(Vec<i64>, Vec<bool>, usize)> {
    let n = pts.len();
    if n == 0 {
        return Ok((vec![], vec![], 0));
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in pts {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    let size = match tile {
        Some(t) if t > 0.0 => t.max(eps * 2.0),
        _ if n > 200_000 => ((x1 - x0).max(y1 - y0) / ((n as f64 / 100_000.0).sqrt().ceil())).max(eps * 50.0),
        _ => f64::INFINITY,
    };
    let (nx, ny) = if size.is_finite() {
        (((x1 - x0) / size).floor() as usize + 1, ((y1 - y0) / size).floor() as usize + 1)
    } else {
        (1, 1)
    };
    let tile_of = |p: &[f64; 2]| -> usize {
        if nx * ny == 1 {
            return 0;
        }
        let tx = (((p[0] - x0) / size).floor() as usize).min(nx - 1);
        let ty = (((p[1] - y0) / size).floor() as usize).min(ny - 1);
        ty * nx + tx
    };
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); nx * ny];
    for (i, p) in pts.iter().enumerate() {
        members[tile_of(p)].push(i);
    }
    let global: RTree<GeomWithData<[f64; 2], usize>> =
        RTree::bulk_load(pts.iter().enumerate().map(|(i, p)| GeomWithData::new(*p, i)).collect());
    let eps2 = eps * eps;
    // Neighbourhood of a point within its tile plus halo (exact: the halo is `eps` wide).
    let neighbours = |tree: &RTree<GeomWithData<[f64; 2], usize>>, p: &[f64; 2]| -> Vec<usize> {
        let mut v: Vec<usize> = tree.locate_within_distance(*p, eps2).map(|q| q.data).collect();
        v.sort_unstable();
        v
    };
    let halo_tree = |t: usize| -> RTree<GeomWithData<[f64; 2], usize>> {
        if nx * ny == 1 {
            return RTree::new();
        }
        let (tx, ty) = ((t % nx) as f64, (t / nx) as f64);
        let env = rstar::AABB::from_corners(
            [x0 + tx * size - eps, y0 + ty * size - eps],
            [x0 + (tx + 1.0) * size + eps, y0 + (ty + 1.0) * size + eps],
        );
        RTree::bulk_load(
            global.locate_in_envelope(&env).map(|q| GeomWithData::new(*q.geom(), q.data)).collect(),
        )
    };
    ctx.stage("clustering: core points", Some((nx * ny) as u64 * 2));
    // Pass 1: exact core flags, tile by tile.
    let mut core = vec![false; n];
    for (t, members_t) in members.iter().enumerate() {
        ctx.step(t as u64)?;
        if members_t.is_empty() {
            continue;
        }
        let local = halo_tree(t);
        let tree = if nx * ny == 1 { &global } else { &local };
        for &i in members_t {
            core[i] = neighbours(tree, &pts[i]).len() >= min_points;
        }
    }
    // Pass 2: join core neighbours globally; border points remember their lowest-id core neighbour.
    let mut dsu = Dsu((0..n).collect());
    let mut border_of: Vec<Option<usize>> = vec![None; n];
    for (t, members_t) in members.iter().enumerate() {
        ctx.step((nx * ny + t) as u64)?;
        if members_t.is_empty() {
            continue;
        }
        let local = halo_tree(t);
        let tree = if nx * ny == 1 { &global } else { &local };
        for &i in members_t {
            let nb = neighbours(tree, &pts[i]);
            if core[i] {
                for q in nb {
                    if core[q] {
                        dsu.union(i, q);
                    }
                }
            } else {
                border_of[i] = nb.into_iter().find(|&q| core[q]);
            }
        }
    }
    // Number clusters by their lowest point index (= lowest fid, since points are fid-sorted).
    let mut label_of_root = std::collections::HashMap::new();
    let mut labels = vec![-1i64; n];
    let mut next = 0i64;
    for i in 0..n {
        let root = if core[i] { Some(dsu.find(i)) } else { border_of[i].map(|c| dsu.find(c)) };
        if let Some(r) = root {
            let l = *label_of_root.entry(r).or_insert_with(|| {
                next += 1;
                next
            });
            labels[i] = l;
        }
    }
    Ok((labels, core, nx * ny))
}

pub fn dbscan(
    input: &LayerFile,
    eps_m: f64,
    min_points: usize,
    tile_m: Option<f64>,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if !(eps_m.is_finite() && eps_m > 0.0) || min_points == 0 {
        return Err(JobError::new(
            "invalid_input",
            "eps must be a positive distance in metres and the minimum points at least 1",
        ));
    }
    let (w, layers) = io::load_all(&[(input, "input")], o, ctx)?;
    let l = &layers[0];
    let mut pts = Vec::with_capacity(l.feats.len());
    let mut idx = Vec::with_capacity(l.feats.len());
    let mut from_centroids = 0u64;
    for (i, f) in l.feats.iter().enumerate() {
        if let Some(g) = &f.geom {
            let p = if geom::dim(g) == 0 && g.point_count() == 1 {
                g.get_point(0)
            } else {
                from_centroids += 1;
                geom::centroid(g).map_err(err)?.get_point(0)
            };
            pts.push([p.0, p.1]);
            idx.push(i);
        }
    }
    let (labels, core, tiles) = dbscan_points(&pts, eps_m, min_points, tile_m, ctx)?;
    let mut fields = l.fields.clone();
    fields.push(FieldDef { name: "cluster_id".into(), ty: FieldType::Integer });
    fields.push(FieldDef { name: "is_core".into(), ty: FieldType::Boolean });
    let mut wr = Writer::create(out, fields, &w, &l.crs_def, o.grid_m)?;
    for (k, &i) in idx.iter().enumerate() {
        let f = &l.feats[i];
        let mut v = io::values(&f.props, &l.fields);
        v.push(json!(labels[k]));
        v.push(json!(core[k]));
        wr.write(f.geom.as_ref(), &v)?;
    }
    let clusters = labels.iter().copied().max().unwrap_or(0).max(0);
    let mut stats = io::input_stats(&[l]);
    stats.insert("clusters".into(), json!(clusters));
    stats.insert("noise".into(), json!(labels.iter().filter(|&&x| x < 0).count()));
    stats.insert("corePoints".into(), json!(core.iter().filter(|&&c| c).count()));
    stats.insert("partitions".into(), json!(tiles));
    stats.insert("epsM".into(), json!(eps_m));
    stats.insert("distanceUnits".into(), json!("metres in the working CRS"));
    if from_centroids > 0 {
        stats.insert("fromCentroids".into(), json!(from_centroids));
    }
    io::vector_output(wr, &w, stats, vec![])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx::quiet(std::env::temp_dir())
    }

    #[test]
    fn known_clusters_noise_and_partition_boundary() {
        // Two dense groups, one straddling x = 100 (a partition edge when tile = 100), plus noise.
        let mut pts = vec![];
        for i in 0..6 {
            pts.push([10.0 + i as f64, 10.0]);
        }
        for i in 0..6 {
            pts.push([97.0 + i as f64, 50.0]);
        }
        pts.push([300.0, 300.0]);
        pts.push([50.0, 200.0]);
        let (a, core_a, t1) = dbscan_points(&pts, 1.5, 3, None, &mut ctx()).unwrap();
        let (b, core_b, t2) = dbscan_points(&pts, 1.5, 3, Some(100.0), &mut ctx()).unwrap();
        assert_eq!(t1, 1);
        assert!(t2 > 1);
        assert_eq!(a, b, "tiling does not change labels");
        assert_eq!(core_a, core_b);
        assert_eq!(&a[0..6], &[1; 6]);
        assert_eq!(&a[6..12], &[2; 6]);
        assert_eq!(&a[12..], &[-1, -1]);
        // On a line of 1 m spacing with eps 1.5, an end point has one neighbour (+ itself = 2 < 3):
        // a border point that still joins the cluster; interior points have 3 and are core.
        assert!(!core_a[0] && core_a[1] && core_a[4] && !core_a[5]);
    }
}
