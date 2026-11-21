//! Time series of a raster value at a point or over a zone, one row per dated raster.
//!
//! Each input raster carries its date (its dataset's validity time, pinned at submission).
//! A date with no usable pixel is kept as a **gap** with the reason (`masked` by the cloud
//! mask, `nodata`, `outside` the raster, or `tooCloudy` above `maxInvalid`) instead of being
//! dropped or interpolated, so charts show where data is missing. Dates outside the optional
//! `[from, to)` filter are left out and counted.

use std::path::Path;

use gdal::vector::Geometry;
use serde_json::{Map, Value, json};

use super::{
    Grid, OnGrid, R, Raster,
    ops::{IndexKind, IndexOn, Spectral, window_for},
};
use crate::{
    analysis::{
        Ctx, JobError, LayerFile, Options, RunOutput,
        io::{self, Working, err},
    },
    crs::Transformer,
    model::{FieldDef, FieldType},
    time,
};

pub struct SeriesParams<'a> {
    pub at: Option<[f64; 2]>,
    pub band: Option<&'a str>,
    pub index: Option<IndexKind>,
    pub spectral: Spectral,
    pub dates: &'a [Option<String>],
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
    pub max_invalid: Option<f64>,
}

struct Sample {
    value: Option<f64>,
    valid_fraction: f64,
    status: &'static str,
}

fn sample(
    r: &Raster,
    target: &Grid,
    mask: Option<&[u8]>,
    p: &SeriesParams,
    o: &Options,
    scratch: &Path,
) -> R<Sample> {
    let n = target.width * target.height;
    let inside: Vec<bool> = (0..n).map(|i| mask.is_none_or(|m| m[i] == 1)).collect();
    let total = inside.iter().filter(|x| **x).count();
    if total == 0 {
        return Ok(Sample { value: None, valid_fraction: 0.0, status: "outside" });
    }
    let (vals, masked) = match p.index {
        Some(k) => {
            let mut ix = IndexOn::new(k, r, None, &p.spectral, target, o, scratch)?;
            let v = ix.strip(0, target.height, target.width)?;
            (v, ix.masked)
        }
        None => {
            let b = p.band.map(|s| r.band(s)).transpose()?.unwrap_or(1);
            let on = OnGrid::new(r, target, None, false, scratch, "options.resampling")?;
            (on.read(b, 0, target.height, target.width, false)?, 0)
        }
    };
    let good: Vec<f64> =
        vals.iter().zip(&inside).filter(|(v, i)| **i && v.is_finite()).map(|(v, _)| *v).collect();
    let frac = good.len() as f64 / total as f64;
    if good.is_empty() {
        let status = if masked > 0 { "masked" } else { "nodata" };
        return Ok(Sample { value: None, valid_fraction: 0.0, status });
    }
    if let Some(m) = p.max_invalid
        && 1.0 - frac > m
    {
        return Ok(Sample { value: None, valid_fraction: frac, status: "tooCloudy" });
    }
    Ok(Sample {
        value: Some(good.iter().sum::<f64>() / good.len() as f64),
        valid_fraction: frac,
        status: "ok",
    })
}

pub fn time_series(
    inputs: &[&LayerFile],
    zone: Option<&LayerFile>,
    p: &SeriesParams,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if inputs.is_empty() {
        return Err(JobError::new("invalid_input", "add at least one dated raster"));
    }
    if p.at.is_none() == zone.is_none() {
        return Err(JobError::new("invalid_input", "choose either a point or a zone to sample"));
    }
    let filter = match (p.from, p.to) {
        (None, None) => None,
        (a, b) => Some(
            time::Interval::new(a.unwrap_or("1900-01-01"), b.unwrap_or("2200-01-01"))
                .map_err(|e| JobError::new("invalid_input", format!("{e:#}")))?,
        ),
    };
    let zone_geom: Option<(Geometry, String)> = match zone {
        Some(z) => {
            let meta = io::open(z, o.aoi)?;
            let w = Working {
                def: "EPSG:4326".into(),
                kind: "native",
                aoi: meta.extent.unwrap_or([-180.0, -90.0, 180.0, 90.0]),
            };
            let layer = io::load(&meta, &w, o.filters.get("zone").map(String::as_str), o, ctx)?;
            let g = layer
                .feats
                .into_iter()
                .filter_map(|f| f.geom)
                .filter(|g| crate::geom::dim(g) == 2)
                .reduce(|a, b| a.union(&b).unwrap_or(a))
                .ok_or_else(|| {
                    JobError::new("invalid_input", format!("{} has no polygon to sample", z.label))
                })?;
            Some((g, meta.crs_def))
        }
        None => None,
    };
    let mut rows: Vec<(String, String, Sample)> = Vec::new();
    let mut filtered = 0u64;
    let scratch = ctx.scratch.clone();
    ctx.stage("sampling dates", Some(inputs.len() as u64));
    for (k, f) in inputs.iter().enumerate() {
        let date = p.dates.get(k).cloned().flatten().ok_or_else(|| {
            JobError::new("invalid_input", format!("{} has no date", f.label))
                .action("Set the raster's date (Details → Time) or add it from an imagery search.")
        })?;
        let date = time::normalize(&date).map_err(|e| JobError::new("invalid_input", format!("{e:#}")))?;
        if filter.as_ref().is_some_and(|i| !i.contains(&date)) {
            filtered += 1;
            continue;
        }
        let r = Raster::open(f)?;
        let s = match (&zone_geom, p.at) {
            (Some((g, _)), _) => {
                let mut gg = g.clone();
                let t = Transformer::new("EPSG:4326", &r.grid.crs, None).map_err(err)?;
                gg = Geometry::from_wkb(&t.wkb(&gg.wkb().map_err(err)?).map_err(err)?).map_err(err)?;
                let e = gg.envelope();
                match window_for(&r.grid, [e.MinX, e.MinY, e.MaxX, e.MaxY]) {
                    Some(win) => {
                        let mask = super::mask_polygons(&win, &[gg], false)?;
                        sample(&r, &win, Some(&mask), p, o, &scratch)?
                    }
                    None => Sample { value: None, valid_fraction: 0.0, status: "outside" },
                }
            }
            (None, Some(at)) => {
                let (x, y) = Transformer::new("EPSG:4326", &r.grid.crs, None)
                    .and_then(|t| t.point(at[0], at[1]))
                    .map_err(err)?;
                match r.grid.pixel(x, y) {
                    Some((c, rr)) => {
                        sample(&r, &r.grid.window(c as isize, rr as isize, 1, 1), None, p, o, &scratch)?
                    }
                    None => Sample { value: None, valid_fraction: 0.0, status: "outside" },
                }
            }
            _ => unreachable!(),
        };
        rows.push((date, f.label.clone(), s));
        ctx.step(k as u64 + 1)?;
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let fields = vec![
        FieldDef { name: "date".into(), ty: FieldType::Text },
        FieldDef { name: "value".into(), ty: FieldType::Real },
        FieldDef { name: "valid_fraction".into(), ty: FieldType::Real },
        FieldDef { name: "status".into(), ty: FieldType::Text },
        FieldDef { name: "source".into(), ty: FieldType::Text },
    ];
    let (geom, crs) = match (&zone_geom, p.at) {
        (Some((g, crs)), _) => (g.clone(), crs.clone()),
        (None, Some(a)) => {
            (Geometry::from_wkt(&format!("POINT({} {})", a[0], a[1])).map_err(err)?, "EPSG:4326".to_string())
        }
        _ => unreachable!(),
    };
    let e = geom.envelope();
    let working = Working { def: "EPSG:4326".into(), kind: "native", aoi: [e.MinX, e.MinY, e.MaxX, e.MaxY] };
    let mut w = io::Writer::create(out, fields, &working, &crs, None)?;
    let mut series = Vec::new();
    for (date, src, s) in &rows {
        w.write(
            Some(&geom),
            &[
                json!(date),
                s.value.map_or(Value::Null, |v| json!(v)),
                json!(s.valid_fraction),
                json!(s.status),
                json!(src),
            ],
        )?;
        series.push(
            json!({"date": date, "value": s.value, "status": s.status, "validFraction": s.valid_fraction}),
        );
    }
    // Linear trend over the valid values (per year).
    let pts: Vec<(f64, f64)> = rows
        .iter()
        .filter_map(|(d, _, s)| {
            Some((time::parse(d).ok()?.timestamp() as f64 / (365.25 * 86_400.0), s.value?))
        })
        .collect();
    let trend = (pts.len() >= 2).then(|| {
        let n = pts.len() as f64;
        let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
        let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
        let sxy: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
        if sxx > 0.0 { sxy / sxx } else { 0.0 }
    });
    let mut stats = Map::new();
    stats.insert("series".into(), Value::Array(series));
    stats.insert("gaps".into(), json!(rows.iter().filter(|r| r.2.value.is_none()).count()));
    stats.insert("filteredOut".into(), json!(filtered));
    stats.insert("trendPerYear".into(), json!(trend));
    stats.insert(
        "measure".into(),
        json!(
            p.index
                .map(|k| k.name().to_string())
                .unwrap_or_else(|| format!("band {}", p.band.unwrap_or("1")))
        ),
    );
    stats.insert(
        "sampling".into(),
        json!(if zone.is_some() { "zone mean (pixel centres inside)" } else { "pixel at the point" }),
    );
    io::vector_output(w, &working, stats, vec![])
}
