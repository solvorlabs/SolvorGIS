// JobError is only built on failure (see analysis/mod.rs).
#![allow(clippy::result_large_err)]

//! Routing and population tools run as jobs (Phase 6, decision 0021): origin–destination
//! matrices, isochrone polygons and exact service areas. Population estimates and maps live in
//! [`crate::location::population`].

use std::path::Path;

use gdal::vector::Geometry;
use serde_json::{Map, Value, json};

use super::{
    Ctx, JobError, LayerFile, Options, RunOutput,
    io::{self, Working},
};
use crate::{
    location::{
        LocationError, Resources,
        population::PopulationProduct,
        routing::{CHUNK, Mode, Objective, Router},
    },
    model::{FieldDef, FieldType},
};

type R<T> = Result<T, JobError>;

fn job_err(e: LocationError) -> JobError {
    let mut j = JobError::new(e.code, e.message);
    j.action = e.action;
    j.retryable = e.retryable;
    j
}

pub fn population_product(res: &Resources) -> R<&PopulationProduct> {
    res.population.as_ref().ok_or_else(|| {
        JobError::new("offline_coverage", "the population product is not installed on this device")
            .action("Download a package or data set that includes WorldPop population.")
    })
}

fn router(res: &Resources) -> R<Router> {
    let g = res.routing.clone().ok_or_else(|| {
        JobError::new("offline_coverage", "the routing graph is not installed on this device")
            .action("Download a package or data set that includes the routing graph.")
    })?;
    Router::open(g).map_err(job_err)
}

fn wgs84() -> Working {
    Working { def: "EPSG:4326".into(), kind: "geographic", aoi: [-180.0, -90.0, 180.0, 90.0] }
}

/// (fid, label, [lon, lat]) of every feature (points, or the point on surface of other shapes).
fn points(
    file: &LayerFile,
    label_field: Option<&str>,
    filter: Option<&str>,
    o: &Options,
    ctx: &mut Ctx,
) -> R<Vec<(i64, String, [f64; 2])>> {
    let meta = io::open(file, o.aoi)?;
    let layer = io::load(&meta, &wgs84(), filter, o, ctx)?;
    if let Some(f) = label_field
        && !layer.fields.iter().any(|d| d.name == f)
    {
        return Err(JobError::new("invalid_input", format!("{} has no field “{f}”", file.label)));
    }
    let mut out = Vec::with_capacity(layer.feats.len());
    for f in layer.feats {
        let Some(g) = f.geom else { continue };
        let p = if g.geometry_type() == gdal_sys::OGRwkbGeometryType::wkbPoint {
            g
        } else {
            crate::geom::point_on_surface(&g).map_err(io::err)?
        };
        let (x, y, _) = p.get_point(0);
        let label = label_field
            .and_then(|lf| f.props.get(lf))
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| f.fid.to_string());
        out.push((f.fid, label, [x, y]));
    }
    Ok(out)
}

fn line(a: [f64; 2], b: [f64; 2]) -> R<Geometry> {
    Geometry::from_wkt(&format!("LINESTRING({} {}, {} {})", a[0], a[1], b[0], b[1])).map_err(io::err)
}

#[allow(clippy::too_many_arguments)]
pub fn od_matrix(
    origins: &LayerFile,
    destinations: &LayerFile,
    mode: Mode,
    objective: Objective,
    label_field: Option<&str>,
    res: &Resources,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let r = router(res)?;
    let src = points(origins, label_field, o.filter.as_deref(), o, ctx)?;
    let dst = points(destinations, label_field, o.filters.get("destinations").map(String::as_str), o, ctx)?;
    if src.is_empty() || dst.is_empty() {
        return Err(JobError::new(
            "invalid_input",
            "the origin and destination layers need at least one feature each",
        ));
    }
    let sp: Vec<[f64; 2]> = src.iter().map(|p| p.2).collect();
    let dp: Vec<[f64; 2]> = dst.iter().map(|p| p.2).collect();
    ctx.stage("travel matrix", None);
    let m = r
        .matrix(&sp, &dp, mode, objective, &mut |done, total| {
            ctx.stage("travel matrix", Some(total as u64));
            ctx.step(done as u64).map_err(|e| LocationError::new("cancelled", e.message))
        })
        .map_err(|e| if e.code == "cancelled" { JobError::cancelled() } else { job_err(e) })?;
    let fields = vec![
        FieldDef { name: "origin_index".into(), ty: FieldType::Integer },
        FieldDef { name: "origin_id".into(), ty: FieldType::Text },
        FieldDef { name: "destination_index".into(), ty: FieldType::Integer },
        FieldDef { name: "destination_id".into(), ty: FieldType::Text },
        FieldDef { name: "status".into(), ty: FieldType::Text },
        FieldDef { name: "distance_m".into(), ty: FieldType::Real },
        FieldDef { name: "time_s".into(), ty: FieldType::Real },
        FieldDef { name: "minutes".into(), ty: FieldType::Real },
    ];
    let w0 = wgs84();
    let mut w = io::Writer::create(out, fields, &w0, "EPSG:4326", None)?;
    let mut counts: Map<String, Value> = Map::new();
    for (i, row) in m.rows.iter().enumerate() {
        for (j, c) in row.iter().enumerate() {
            *counts.entry(c.status.to_string()).or_insert(json!(0)) =
                json!(counts.get(c.status).and_then(Value::as_u64).unwrap_or(0) + 1);
            let g = line(sp[i], dp[j])?;
            w.write(
                Some(&g),
                &[
                    json!(i),
                    json!(src[i].1),
                    json!(j),
                    json!(dst[j].1),
                    json!(c.status),
                    c.distance_m.map_or(Value::Null, |v| json!(v)),
                    c.time_s.map_or(Value::Null, |v| json!(v)),
                    c.time_s.map_or(Value::Null, |v| json!((v / 6.0).round() / 10.0)),
                ],
            )?;
        }
    }
    let mut stats = Map::new();
    stats.insert("origins".into(), json!(src.len()));
    stats.insert("destinations".into(), json!(dst.len()));
    stats.insert("cells".into(), json!(src.len() * dst.len()));
    stats.insert("chunks".into(), json!(m.chunks));
    stats.insert("chunkSize".into(), json!(CHUNK));
    stats.insert("algorithm".into(), json!(m.algorithm));
    stats.insert("mode".into(), json!(mode));
    stats.insert("objective".into(), json!(objective));
    stats.insert("status".into(), Value::Object(counts));
    stats.insert("data".into(), serde_json::to_value(r.data_age()).unwrap_or(Value::Null));
    let mut warnings = vec!["Rows are origin × destination in input order; lines are straight connectors for display, not the routes.".to_string()];
    let unreachable = m.rows.iter().flatten().filter(|c| c.status != "ok").count();
    if unreachable > 0 {
        warnings.push(format!(
            "{unreachable} cell(s) have no route (status shows why); their distance and time are empty."
        ));
    }
    io::vector_output(w, &w0, stats, warnings)
}

fn check_contours(contours: &[f64], by_distance: bool) -> R<Vec<f64>> {
    let mut c: Vec<f64> = contours.iter().copied().filter(|v| v.is_finite() && *v > 0.0).collect();
    c.sort_by(f64::total_cmp);
    c.dedup();
    if c.is_empty() || c.len() > 4 {
        return Err(JobError::new("invalid_input", "give between 1 and 4 contour values"));
    }
    let max = if by_distance { 50.0 } else { 120.0 };
    if c.iter().any(|v| *v > max) {
        return Err(JobError::new(
            "invalid_input",
            format!("contours are limited to {max} {}", if by_distance { "km" } else { "minutes" }),
        ));
    }
    Ok(c)
}

pub fn isochrone(
    origin: [f64; 2],
    mode: Mode,
    contours: &[f64],
    by_distance: bool,
    res: &Resources,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let c = check_contours(contours, by_distance)?;
    let r = router(res)?;
    ctx.stage("isochrones", None);
    let v = r.isochrone(origin, mode, &c, by_distance).map_err(job_err)?;
    let unit = if by_distance { "km" } else { "min" };
    let fields = vec![
        FieldDef { name: "contour".into(), ty: FieldType::Real },
        FieldDef { name: "unit".into(), ty: FieldType::Text },
        FieldDef { name: "mode".into(), ty: FieldType::Text },
        FieldDef { name: "method".into(), ty: FieldType::Text },
    ];
    let w0 = wgs84();
    let mut w = io::Writer::create(out, fields, &w0, "EPSG:4326", None)?;
    let mut feats: Vec<(f64, Geometry)> = Vec::new();
    for f in v["features"].as_array().into_iter().flatten() {
        let g = crate::geom::from_geojson(&f["geometry"]).map_err(io::err)?;
        let value = f["properties"]["contour"].as_f64().unwrap_or(0.0);
        feats.push((value, io::valid_output(g)?));
    }
    feats.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (value, g) in &feats {
        w.write(
            Some(g),
            &[json!(value), json!(unit), json!(mode), json!("isochrone polygon (approximate grid contour)")],
        )?;
    }
    let mut stats = Map::new();
    stats.insert("origin".into(), json!(origin));
    stats.insert("contours".into(), json!(c));
    stats.insert("unit".into(), json!(unit));
    stats.insert("mode".into(), json!(mode));
    stats.insert("method".into(), json!("isochrone polygon (approximate grid contour)"));
    stats.insert("data".into(), serde_json::to_value(r.data_age()).unwrap_or(Value::Null));
    let warnings = vec![
        "Isochrone polygons are contoured on a grid and approximate the reachable area: they can fall short of or exceed the exact reach by up to a few hundred metres (Phase 0 measured 225–263 m on the oracle graph). Use a service area for exact reachable roads.".to_string(),
        format!("Graph coverage: {} with a {:.0} km boundary buffer; areas beyond it are not reached.", r.graph.region, r.graph.buffer_m / 1000.0),
    ];
    io::vector_output(w, &w0, stats, warnings)
}

#[allow(clippy::too_many_arguments)]
pub fn service_area(
    origin: [f64; 2],
    mode: Mode,
    contours: &[f64],
    by_distance: bool,
    footprint_m: Option<f64>,
    res: &Resources,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let c = check_contours(contours, by_distance)?;
    let r = router(res)?;
    let limit_units: Vec<f64> = c.iter().map(|v| if by_distance { v * 1000.0 } else { v * 60.0 }).collect();
    let max = *limit_units.last().expect("non-empty");
    ctx.stage("service area", None);
    let edges = r.expansion(origin, mode, max, by_distance).map_err(job_err)?;
    let unit = if by_distance { "km" } else { "min" };
    let w0 = wgs84();
    let mut stats = Map::new();
    stats.insert("origin".into(), json!(origin));
    stats.insert("contours".into(), json!(c));
    stats.insert("unit".into(), json!(unit));
    stats.insert("mode".into(), json!(mode));
    stats.insert("edges".into(), json!(edges.len()));
    stats.insert("data".into(), serde_json::to_value(r.data_age()).unwrap_or(Value::Null));
    let band_of = |time: f64, dist: f64| -> Option<usize> {
        let v = if by_distance { dist } else { time };
        limit_units.iter().position(|l| v <= *l)
    };
    let mut warnings = vec![
        "Exact service area: road edges whose far end is reached within the limit (edge expansion with exact durations and distances). Partly reachable edges are left out.".to_string(),
        format!("Graph coverage: {} with a {:.0} km boundary buffer.", r.graph.region, r.graph.buffer_m / 1000.0),
    ];
    match footprint_m {
        None => {
            stats.insert("method".into(), json!("service area (exact reachable edges)"));
            let fields = vec![
                FieldDef { name: "contour".into(), ty: FieldType::Real },
                FieldDef { name: "unit".into(), ty: FieldType::Text },
                FieldDef { name: "time_s".into(), ty: FieldType::Real },
                FieldDef { name: "distance_m".into(), ty: FieldType::Real },
                FieldDef { name: "mode".into(), ty: FieldType::Text },
            ];
            let mut w = io::Writer::create(out, fields, &w0, "EPSG:4326", None)?;
            for (coords, t, d) in &edges {
                let Some(b) = band_of(*t, *d) else { continue };
                let wkt = format!(
                    "LINESTRING({})",
                    coords.iter().map(|p| format!("{} {}", p[0], p[1])).collect::<Vec<_>>().join(",")
                );
                let g = Geometry::from_wkt(&wkt).map_err(io::err)?;
                w.write(Some(&g), &[json!(c[b]), json!(unit), json!(t), json!(d), json!(mode)])?;
            }
            io::vector_output(w, &w0, stats, warnings)
        }
        Some(buf) => {
            if !(5.0..=500.0).contains(&buf) {
                return Err(JobError::new(
                    "invalid_input",
                    "the footprint buffer must be between 5 and 500 m",
                ));
            }
            stats.insert(
                "method".into(),
                json!(format!("service-area footprint (reached edges buffered by {buf} m)")),
            );
            stats.insert("footprintM".into(), json!(buf));
            // Buffer in a local metric CRS (UTM of the origin), union per cumulative band.
            let zone = (((origin[0] + 180.0) / 6.0).floor() as i32).clamp(0, 59) + 1;
            let utm = format!("EPSG:{}", if origin[1] >= 0.0 { 32600 } else { 32700 } + zone);
            let wm = Working {
                def: utm.clone(),
                kind: "utm",
                aoi: [origin[0] - 1.0, origin[1] - 1.0, origin[0] + 1.0, origin[1] + 1.0],
            };
            let t = crate::crs::Transformer::new("EPSG:4326", &utm, Some(wm.aoi)).map_err(io::err)?;
            let fields = vec![
                FieldDef { name: "contour".into(), ty: FieldType::Real },
                FieldDef { name: "unit".into(), ty: FieldType::Text },
                FieldDef { name: "mode".into(), ty: FieldType::Text },
                FieldDef { name: "edges".into(), ty: FieldType::Integer },
                FieldDef { name: "area_km2".into(), ty: FieldType::Real },
            ];
            let mut w = io::Writer::create(out, fields, &wm, "EPSG:4326", None)?;
            for (b, value) in c.iter().enumerate() {
                ctx.check()?;
                let mut parts: Vec<Geometry> = Vec::new();
                for (coords, tt, d) in &edges {
                    if band_of(*tt, *d).is_some_and(|x| x <= b) {
                        let wkt = format!(
                            "LINESTRING({})",
                            coords.iter().map(|p| format!("{} {}", p[0], p[1])).collect::<Vec<_>>().join(",")
                        );
                        let g = Geometry::from_wkt(&wkt).map_err(io::err)?;
                        let gm = Geometry::from_wkb(
                            &t.wkb(&crate::import::iso_wkb(&g).map_err(io::err)?).map_err(io::err)?,
                        )
                        .map_err(io::err)?;
                        parts.push(gm.buffer(buf, 4).map_err(io::err)?);
                    }
                }
                let n = parts.len();
                let refs: Vec<&Geometry> = parts.iter().collect();
                let Some(u) = crate::geom::union_all(&refs).map_err(io::err)? else { continue };
                let u = io::valid_output(u)?;
                let area = u.area() / 1e6;
                w.write(
                    Some(&u),
                    &[json!(value), json!(unit), json!(mode), json!(n), json!((area * 1e4).round() / 1e4)],
                )?;
            }
            warnings.push(format!("The footprint is the reached roads buffered by {buf} m: an explicit, reproducible catchment shape (not an isochrone contour)."));
            io::vector_output(w, &wm, stats, warnings)
        }
    }
}
