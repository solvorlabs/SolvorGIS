//! WorldPop population products: year and field selection, population estimates in polygon
//! footprints, and count or density maps (decision 0021).
//!
//! The catalogue's `worldpop.population` dataset lists, per year, the fields present in the
//! downloaded product (total, female, male and age groups where the product has them). A field
//! that is not in the product for a year is refused with the list of available fields: nothing
//! is interpolated or borrowed from another year.
//!
//! **Estimates** use the Phase 4 count-preserving rule (`fractional`): each 100 m cell counts
//! with the share of its area inside the footprint, so splitting an area never creates or loses
//! people. Results record the source product, year, field, units (people), the rule, the grid
//! and whether a footprint extends beyond the population grid (then only the covered part is
//! counted, and the result says so).
//!
//! **Maps** are either people per cell (*count*) or people per km² (*density*); density divides
//! by each cell's ellipsoidal area (geographic cells shrink towards the poles).

// JobError is only built on failure (see analysis/mod.rs).
#![allow(clippy::result_large_err)]

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::LocationError;
use crate::{
    analysis::{
        Ctx, JobError, LayerFile, Options, RunOutput,
        io::{self, Working},
        raster::{
            Grid, OnGrid, OutType, R, Raster, RasterWriter,
            ops::{polygons_in, window_for},
            zonal::{ZonalRule, zone_stats},
        },
    },
    model::{FieldDef, FieldType},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PopField {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
    /// Upstream file(s) the field was taken or summed from.
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PopYear {
    pub year: u32,
    pub fields: Vec<PopField>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PopulationProduct {
    pub logical_id: String,
    pub product: String,
    pub units: String,
    pub licence: String,
    pub attribution: String,
    pub resolution: String,
    pub default_year: u32,
    pub years: Vec<PopYear>,
    pub dataset_version: String,
    pub revision: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PopStyle {
    #[default]
    Count,
    Density,
}

impl PopulationProduct {
    pub fn field(&self, year: Option<u32>, id: &str) -> Result<(&PopYear, &PopField), LocationError> {
        let y = year.unwrap_or(self.default_year);
        let py = self.years.iter().find(|p| p.year == y).ok_or_else(|| {
            LocationError::invalid(format!(
                "{} has no data for {y}; available years: {}",
                self.product,
                self.years.iter().map(|p| p.year.to_string()).collect::<Vec<_>>().join(", ")
            ))
        })?;
        let f = py.fields.iter().find(|f| f.id == id).ok_or_else(|| {
            LocationError::invalid(format!(
                "the downloaded {} product for {y} has no field “{id}”; available: {}",
                self.product,
                py.fields.iter().map(|f| f.id.as_str()).collect::<Vec<_>>().join(", ")
            ))
        })?;
        Ok((py, f))
    }
}

/// Resolve the population product of a catalogue (the first dataset of kind `population`).
pub fn product_from_catalog(
    catalog: &Value,
    file: &dyn Fn(&str) -> Option<PathBuf>,
) -> Option<PopulationProduct> {
    let d = catalog["datasets"].as_array()?.iter().find(|d| d["kind"] == "population")?;
    let p = &d["population"];
    let mut years = Vec::new();
    for y in p["years"].as_array()? {
        let mut fields = Vec::new();
        for f in y["fields"].as_array().into_iter().flatten() {
            let Some(path) = f["path"].as_str().and_then(file) else { continue };
            fields.push(PopField {
                id: f["id"].as_str()?.to_string(),
                label: f["label"].as_str().unwrap_or_default().to_string(),
                path,
                source: f["source"].as_str().unwrap_or_default().to_string(),
            });
        }
        if !fields.is_empty() {
            years.push(PopYear { year: y["year"].as_u64()? as u32, fields });
        }
    }
    if years.is_empty() {
        return None;
    }
    Some(PopulationProduct {
        logical_id: d["logicalId"].as_str()?.to_string(),
        product: p["product"].as_str().unwrap_or("WorldPop").to_string(),
        units: p["units"].as_str().unwrap_or("people").to_string(),
        licence: d["licence"].as_str().unwrap_or_default().to_string(),
        attribution: d["attribution"].as_str().unwrap_or_default().to_string(),
        resolution: d["resolution"].as_str().unwrap_or_default().to_string(),
        default_year: p["defaultYear"].as_u64().map(|y| y as u32).unwrap_or(years[0].year),
        years,
        dataset_version: catalog["version"].as_str().unwrap_or_default().to_string(),
        revision: d["revisionId"].as_str().unwrap_or_default().to_string(),
    })
}

fn job_err(e: LocationError) -> JobError {
    let mut j = JobError::new(e.code, e.message);
    j.action = e.action;
    j
}

fn safe_field(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect()
}

/// Population per zone for one year and one or more fields.
pub fn estimate(
    zones: &LayerFile,
    product: &PopulationProduct,
    year: Option<u32>,
    fields: &[String],
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let fields: Vec<String> = if fields.is_empty() { vec!["total".into()] } else { fields.to_vec() };
    let mut chosen = Vec::new();
    for f in &fields {
        let (py, pf) = product.field(year, f).map_err(job_err)?;
        chosen.push((py.year, pf.clone()));
    }
    let y = chosen[0].0;
    let rasters: Vec<Raster> = chosen
        .iter()
        .map(|(_, f)| {
            Raster::open(&LayerFile { path: f.path.clone(), layer: "raster".into(), label: f.label.clone() })
        })
        .collect::<R<_>>()?;
    let grid = rasters[0].grid.clone();
    let feats = polygons_in(zones, &grid.crs, o.filter.as_deref(), o, ctx)?;
    if feats.is_empty() {
        return Err(JobError::new(
            "invalid_input",
            format!("{} has no polygons in the chosen area", zones.label),
        ));
    }
    let ons: Vec<OnGrid> = rasters
        .iter()
        .map(|r| OnGrid::new(r, &r.grid, None, false, &ctx.scratch.clone(), "options.resampling"))
        .collect::<R<_>>()?;
    let meta = io::open(zones, o.aoi)?;
    let working = Working {
        def: grid.crs.clone(),
        kind: "native",
        aoi: meta.extent.unwrap_or([-180.0, -90.0, 180.0, 90.0]),
    };
    let zone_fields = feats[0].1.clone();
    let mut out_fields = zone_fields.clone();
    let names: Vec<String> = chosen.iter().map(|(_, f)| format!("pop_{}_{y}", safe_field(&f.id))).collect();
    for n in &names {
        out_fields.push(FieldDef { name: n.clone(), ty: FieldType::Real });
    }
    out_fields.push(FieldDef { name: "pop_partial".into(), ty: FieldType::Integer });
    let mut w = io::Writer::create(out, out_fields, &working, &meta.crs_def, None)?;
    let ext = grid.extent();
    ctx.stage("population in areas", Some(feats.len() as u64));
    let mut totals = vec![0.0f64; chosen.len()];
    let mut partial = 0u64;
    // Per-zone values (first 100 zones) for display, labelled by a contour, name or feature id.
    let mut rows: Vec<Value> = Vec::new();
    for (k, (f, _)) in feats.iter().enumerate() {
        let mut props = io::values(&f.props, &zone_fields);
        let mut outside = false;
        match &f.geom {
            Some(g) if crate::geom::dim(g) == 2 => {
                let e = g.envelope();
                outside = e.MinX < ext[0] || e.MinY < ext[1] || e.MaxX > ext[2] || e.MaxY > ext[3];
                for (i, on) in ons.iter().enumerate() {
                    let st = zone_stats(on, 1, g, ZonalRule::Fractional, ctx)?;
                    totals[i] += st.sum;
                    props.push(json!((st.sum * 1000.0).round() / 1000.0));
                }
            }
            _ => props.extend(std::iter::repeat_n(Value::Null, ons.len())),
        }
        if outside {
            partial += 1;
        }
        if rows.len() < 100 {
            let label = ["contour", "name", "naam"]
                .iter()
                .find_map(|k| {
                    f.props.get(*k).filter(|v| !v.is_null()).map(|v| match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                })
                .unwrap_or_else(|| f.fid.to_string());
            let vals: Map<String, Value> = chosen
                .iter()
                .zip(&props[props.len() - ons.len()..])
                .map(|((_, pf), v)| (pf.id.clone(), v.clone()))
                .collect();
            rows.push(json!({"fid": f.fid, "label": label, "contour": f.props.get("contour"), "partial": outside, "values": vals}));
        }
        props.push(json!(outside as i64));
        w.write(f.geom.as_ref(), &props)?;
        ctx.step(k as u64 + 1)?;
    }
    let mut stats = Map::new();
    stats.insert("product".into(), json!(product.product));
    stats.insert("logicalId".into(), json!(product.logical_id));
    stats.insert("revision".into(), json!(product.revision));
    stats.insert("datasetVersion".into(), json!(product.dataset_version));
    stats.insert("year".into(), json!(y));
    stats.insert("units".into(), json!(product.units));
    stats.insert("rule".into(), json!("fractional cell coverage (count-preserving)"));
    stats.insert(
        "boundary".into(),
        json!("cells on a footprint edge count with the share of their area inside it"),
    );
    stats.insert("licence".into(), json!(product.licence));
    stats.insert("attribution".into(), json!(product.attribution));
    stats.insert("resolution".into(), json!(product.resolution));
    stats.insert("zones".into(), json!(feats.len()));
    stats.insert("partialZones".into(), json!(partial));
    stats.insert(
        "fields".into(),
        Value::Array(
            chosen
                .iter()
                .zip(&names)
                .zip(&totals)
                .map(|(((_, f), n), t)| json!({"id": f.id, "label": f.label, "column": n, "total": (t * 1000.0).round() / 1000.0, "source": f.source}))
                .collect(),
        ),
    );
    stats.insert("total".into(), json!((totals[0] * 1000.0).round() / 1000.0));
    stats.insert("perZone".into(), Value::Array(rows));
    stats.insert("grid".into(), grid.to_json());
    let mut warnings = Vec::new();
    if partial > 0 {
        warnings.push(format!(
            "{partial} footprint(s) extend beyond the population grid; their totals count only the covered part (pop_partial = 1)."
        ));
    }
    warnings.push(format!("Estimates from {} ({y}); modelled counts, not a census.", product.product));
    io::vector_output(w, &working, stats, warnings)
}

/// Ellipsoidal area (km²) of a geographic cell between two latitudes and of a longitude width.
fn cell_area_km2(lat0: f64, lat1: f64, dlon: f64) -> f64 {
    // Authalic-latitude area on the WGS 84 ellipsoid (exact for a lat/lon quadrangle).
    let a: f64 = 6_378_137.0;
    let f: f64 = 1.0 / 298.257_223_563;
    let e2 = f * (2.0 - f);
    let e = e2.sqrt();
    let q = |phi: f64| {
        let s = phi.to_radians().sin();
        (1.0 - e2) * (s / (1.0 - e2 * s * s) - (1.0 / (2.0 * e)) * ((1.0 - e * s) / (1.0 + e * s)).ln())
    };
    (a * a / 2.0 * dlon.to_radians() * (q(lat1) - q(lat0))).abs() / 1e6
}

/// A count or density raster for one year and field, optionally cut to `aoi` [w, s, e, n].
pub fn map(
    product: &PopulationProduct,
    year: Option<u32>,
    field: &str,
    style: PopStyle,
    aoi: Option<[f64; 4]>,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let (py, pf) = product.field(year, field).map_err(job_err)?;
    let r =
        Raster::open(&LayerFile { path: pf.path.clone(), layer: "raster".into(), label: pf.label.clone() })?;
    let grid: Grid = match aoi {
        Some(b) => window_for(&r.grid, b).ok_or_else(|| {
            JobError::new("offline_coverage", "the chosen area is outside the population grid")
        })?,
        None => r.grid.clone(),
    };
    let geographic =
        gdal::spatial_ref::SpatialRef::from_definition(&grid.crs).map(|s| s.is_geographic()).unwrap_or(false);
    if style == PopStyle::Density && !geographic {
        return Err(JobError::new("invalid_crs", "density maps need the product's geographic grid"));
    }
    let on = OnGrid::new(&r, &grid, None, false, &ctx.scratch.clone(), "options.resampling")?;
    let unit = match style {
        PopStyle::Count => "people per cell",
        PopStyle::Density => "people per km²",
    };
    let mut w =
        RasterWriter::create(out, &grid, &[format!("{} {} ({unit})", pf.label, py.year)], OutType::Float)?;
    w.band_meta(1, 1.0, 0.0, unit)?;
    w.meta("SOLVOR_POPULATION_PRODUCT", &product.product)?;
    w.meta("SOLVOR_POPULATION_YEAR", &py.year.to_string())?;
    w.meta("SOLVOR_POPULATION_FIELD", &pf.id)?;
    let (rx, ry) = grid.res();
    let rows = 256usize;
    ctx.stage("population map", Some(grid.height as u64));
    let mut total = 0.0;
    let mut r0 = 0;
    while r0 < grid.height {
        let n = rows.min(grid.height - r0);
        let mut vals = on.read(1, r0, n, grid.width, false)?;
        for (i, v) in vals.iter_mut().enumerate() {
            if !v.is_finite() {
                continue;
            }
            total += *v;
            if style == PopStyle::Density {
                let row = r0 + i / grid.width;
                let lat0 = grid.gt[3] + row as f64 * ry;
                *v /= cell_area_km2(lat0, lat0 + ry, rx.abs());
            }
        }
        w.write(1, r0, n, &vals)?;
        r0 += n;
        ctx.step(r0 as u64)?;
    }
    let mut stats = Map::new();
    stats.insert("product".into(), json!(product.product));
    stats.insert("year".into(), json!(py.year));
    stats.insert("field".into(), json!(pf.id));
    stats.insert("fieldLabel".into(), json!(pf.label));
    stats.insert("style".into(), json!(style));
    stats.insert("units".into(), json!(unit));
    stats.insert("totalPeople".into(), json!((total * 1000.0).round() / 1000.0));
    stats.insert("licence".into(), json!(product.licence));
    stats.insert("attribution".into(), json!(product.attribution));
    w.finish(stats, vec![format!("Modelled estimates from {} ({}).", product.product, py.year)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_area() {
        // A 3 arc-second cell at 52° N: ≈ 92.6 m × 57.1 m ≈ 0.00528 km².
        let d = 3.0 / 3600.0;
        let a = cell_area_km2(52.0, 52.0 + d, d);
        assert!((a - 0.00528).abs() < 0.0001, "{a}");
        // The whole sphere band adds up: 1° band at the equator ≈ 12 308 km² per degree of longitude.
        let eq = cell_area_km2(0.0, 1.0, 1.0);
        assert!((eq - 12_308.0).abs() < 20.0, "{eq}");
    }
}
