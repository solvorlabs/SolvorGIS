//! Zonal statistics of a raster band per polygon.
//!
//! Three pixel rules, always chosen explicitly:
//! - `centre`: a pixel counts fully when its centre is inside the zone (or on its boundary);
//! - `allTouched`: every pixel the zone touches counts fully;
//! - `fractional`: a pixel counts with the fraction of its area inside the zone. This is the
//!   rule for **count data** such as WorldPop population per pixel: a zone's total is
//!   Σ value × covered fraction, so splitting an area into zones never creates or loses people.
//!
//! Fractions are computed exactly with GEOS in the raster's CRS (pixels fully inside a zone are
//! detected with a prepared geometry and skip the intersection). For a geographic raster the
//! fraction is taken in degree space, which differs from the true area fraction by less than
//! the change of cos(latitude) across one pixel (about 1e-5 for 100 m pixels at 52° N).

use std::path::Path;

use gdal::vector::{Geometry, OGRwkbGeometryType};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use solvor_gis_engine::geometry::Prepared;

use super::{OnGrid, R, Raster, ops::polygons_in};
use crate::{
    analysis::{
        Ctx, JobError, LayerFile, Options, RunOutput,
        io::{self, Working, err},
    },
    model::{FieldDef, FieldType},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZonalRule {
    Centre,
    AllTouched,
    Fractional,
}

/// Running statistics of one zone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ZoneStats {
    /// Σ weight of valid pixels (pixel count; fractional under the fractional rule).
    pub count: f64,
    pub sum: f64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// Σ weight of NoData pixels inside the zone.
    pub nodata: f64,
}

impl ZoneStats {
    pub fn add(&mut self, v: f64, w: f64) {
        if w <= 0.0 {
            return;
        }
        if !v.is_finite() {
            self.nodata += w;
            return;
        }
        self.count += w;
        self.sum += v * w;
        self.min = Some(self.min.map_or(v, |m| m.min(v)));
        self.max = Some(self.max.map_or(v, |m| m.max(v)));
    }
    pub fn mean(&self) -> Option<f64> {
        (self.count > 0.0).then(|| self.sum / self.count)
    }
}

fn pixel_geometry(rule: ZonalRule) -> R<Geometry> {
    if rule == ZonalRule::Centre {
        return Geometry::empty(OGRwkbGeometryType::wkbPoint).map_err(err);
    }
    let mut ring = Geometry::empty(OGRwkbGeometryType::wkbLinearRing).map_err(err)?;
    for point in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)] {
        ring.add_point_2d(point);
    }
    let mut polygon = Geometry::empty(OGRwkbGeometryType::wkbPolygon).map_err(err)?;
    polygon.add_geometry(ring).map_err(err)?;
    Ok(polygon)
}

fn set_pixel_bounds(pixel: &mut Geometry, x0: f64, y0: f64, x1: f64, y1: f64) {
    let mut ring = pixel.get_geometry(0);
    for (i, point) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)].into_iter().enumerate() {
        ring.set_point_2d(i, point);
    }
}

/// Statistics of one zone (geometry in the raster CRS) over a band on the raster's own grid.
pub fn zone_stats(on: &OnGrid, band: usize, g: &Geometry, rule: ZonalRule, ctx: &Ctx) -> R<ZoneStats> {
    let grid = &on.raster.grid;
    let e = g.envelope();
    let mut st = ZoneStats::default();
    let Some(win) = super::ops::window_for(grid, [e.MinX, e.MinY, e.MaxX, e.MaxY]) else {
        return Ok(st);
    };
    let col0 = ((win.gt[0] - grid.gt[0]) / grid.gt[1]).round() as usize;
    let row0 = ((win.gt[3] - grid.gt[3]) / grid.gt[5]).round() as usize;
    let prep = Prepared::new(g);
    let (rx, ry) = grid.res();
    let pix_area = (rx * ry).abs();
    let mut pixel = pixel_geometry(rule)?;
    let rows_per_read = (65536 / win.width).clamp(1, 64);
    for start in (0..win.height).step_by(rows_per_read) {
        ctx.check()?;
        let rows = rows_per_read.min(win.height - start);
        let vals = on.read_at(band, col0, row0 + start, win.width, rows, false)?;
        for (r, values) in vals.chunks_exact(win.width).enumerate() {
            ctx.check()?;
            let y0 = grid.gt[3] + (row0 + start + r) as f64 * ry;
            let y1 = y0 + ry;
            for (c, &value) in values.iter().enumerate() {
                let x0 = grid.gt[0] + (col0 + c) as f64 * rx;
                let x1 = x0 + rx;
                let w = match rule {
                    ZonalRule::Centre => {
                        pixel.set_point_2d(0, ((x0 + x1) / 2.0, (y0 + y1) / 2.0));
                        if prep.intersects(&pixel) { 1.0 } else { 0.0 }
                    }
                    ZonalRule::AllTouched => {
                        set_pixel_bounds(&mut pixel, x0, y0.min(y1), x1, y0.max(y1));
                        if prep.intersects(&pixel) { 1.0 } else { 0.0 }
                    }
                    ZonalRule::Fractional => {
                        set_pixel_bounds(&mut pixel, x0, y0.min(y1), x1, y0.max(y1));
                        if prep.contains(&pixel) {
                            1.0
                        } else if prep.intersects(&pixel) {
                            g.intersection(&pixel).map(|i| i.area()).unwrap_or(0.0) / pix_area
                        } else {
                            0.0
                        }
                    }
                };
                st.add(value, w.min(1.0));
            }
        }
    }
    Ok(st)
}

pub fn zonal(
    zones: &LayerFile,
    raster: &LayerFile,
    band: Option<&str>,
    rule: ZonalRule,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let r = Raster::open(raster)?;
    let b = band.map(|s| r.band(s)).transpose()?.unwrap_or(1);
    let feats = polygons_in(zones, &r.grid.crs, o.filter.as_deref(), o, ctx)?;
    if feats.is_empty() {
        return Err(JobError::new(
            "invalid_input",
            format!("{} has no zones in the chosen area", zones.label),
        ));
    }
    let on = OnGrid::new(&r, &r.grid, None, false, &ctx.scratch.clone(), "options.resampling")?;
    let meta = io::open(zones, o.aoi)?;
    let working = Working {
        def: r.grid.crs.clone(),
        kind: "native",
        aoi: meta.extent.unwrap_or([-180.0, -90.0, 180.0, 90.0]),
    };
    let zone_fields = feats[0].1.clone();
    let p = o.prefix.clone().unwrap_or_else(|| "zs_".into());
    let mut fields = zone_fields.clone();
    for (n, ty) in [
        ("count", FieldType::Real),
        ("sum", FieldType::Real),
        ("mean", FieldType::Real),
        ("min", FieldType::Real),
        ("max", FieldType::Real),
        ("nodata", FieldType::Real),
    ] {
        fields.push(FieldDef { name: format!("{p}{n}"), ty });
    }
    let mut w = io::Writer::create(out, fields, &working, &meta.crs_def, None)?;
    ctx.stage("zonal statistics", Some(feats.len() as u64));
    let (mut total_sum, mut total_count, mut empty) = (0.0, 0.0, 0u64);
    for (k, (f, _)) in feats.iter().enumerate() {
        let st = match &f.geom {
            Some(g) if crate::geom::dim(g) == 2 => zone_stats(&on, b, g, rule, ctx)?,
            _ => ZoneStats::default(),
        };
        if st.count == 0.0 {
            empty += 1;
        }
        total_sum += st.sum;
        total_count += st.count;
        let mut props = io::values(&f.props, &zone_fields);
        let num = |x: Option<f64>| x.map_or(Value::Null, |v| json!(v));
        props.extend([
            json!(st.count),
            if st.count > 0.0 { json!(st.sum) } else { Value::Null },
            num(st.mean()),
            num(st.min),
            num(st.max),
            json!(st.nodata),
        ]);
        w.write(f.geom.as_ref(), &props)?;
        ctx.step(k as u64 + 1)?;
    }
    let mut stats = Map::new();
    stats.insert("rule".into(), json!(rule));
    stats.insert("band".into(), json!(b));
    stats.insert("zones".into(), json!(feats.len()));
    stats.insert("emptyZones".into(), json!(empty));
    stats.insert("totalSum".into(), json!(total_sum));
    stats.insert("totalCount".into(), json!(total_count));
    stats.insert("rasterCrs".into(), json!(r.grid.crs));
    io::vector_output(w, &working, stats, vec![])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_stats() {
        let mut s = ZoneStats::default();
        s.add(10.0, 1.0);
        s.add(20.0, 0.5);
        s.add(f64::NAN, 0.25);
        assert_eq!(s.count, 1.5);
        assert_eq!(s.sum, 20.0);
        assert_eq!(s.nodata, 0.25);
        assert_eq!(s.min, Some(10.0));
        assert!((s.mean().unwrap() - 20.0 / 1.5).abs() < 1e-12);
    }
}
