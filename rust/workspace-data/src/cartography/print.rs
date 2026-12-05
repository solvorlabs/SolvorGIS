//! Build a print scene from a project document and one of its layouts (decision 0022).
//!
//! The scene is resolved here, once, from the saved document and the installed data: basemap,
//! visible layers in draw order (public data-set layers, project datasets, rasters), labels,
//! legend, scale bar, north arrow and attribution. The preview and every export format render
//! this same scene ([`solvor_print_export::map`]).
//!
//! * **Page projection.** Web Mercator, like the map. The layout scale 1:S holds at the frame
//!   centre: projected metres per page millimetre = S / 1000 / cos φ.
//! * **Zoom-dependent styling** (rule and label scale ranges) uses the zoom that shows the same
//!   scale on screen at the frame centre (`zoom_for_scale`).
//! * **Permitted imagery.** Data-set imagery and hillshade, and project rasters, are exported.
//!   Live map services are left out (their terms are not known) and reported.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufWriter},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    DriverManager,
    raster::{Buffer, RasterCreationOptions},
    vector::Geometry,
};
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use solvor_gis_engine::dataset::DataSet;
use solvor_print_export::{
    Rect,
    map::{Element, LabelItem, LegendGroup, LegendItem, MapScene, PageSpec, Rgba, SceneLayer, Shape},
};

use super::{
    source::Source,
    style::{
        LayerStyle, Part, feature_color, hex_rgb, label_from_parts, legend_entries, matching_rule,
        parse_template, ramp_colors, zoom_for_scale,
    },
};
use crate::{blobs::Blobs, expr, model::DatasetKind, pmtiles, raster, store::FeatureStore};

const R: f64 = 6_378_137.0;
const ORIGIN: f64 = 20_037_508.342_789_244;
/// CSS pixel in mm (map widths and radii are given in screen pixels).
const PX_MM: f64 = 25.4 / 96.0;
pub const MAX_SHAPES: usize = 400_000;

pub fn merc(lon: f64, lat: f64) -> [f64; 2] {
    let lat = lat.clamp(-85.051_128, 85.051_128);
    [R * lon.to_radians(), R * ((std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0).tan()).ln()]
}

pub fn unmerc(x: f64, y: f64) -> [f64; 2] {
    [(x / R).to_degrees(), (2.0 * (y / R).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees()]
}

pub fn rgba(hex: &str, alpha: f64) -> Rgba {
    let c = hex_rgb(hex);
    [c[0], c[1], c[2], alpha]
}

/// What the scene builder needs from its host.
pub struct PrintInputs<'a> {
    pub doc: &'a Value,
    pub layout_id: &'a str,
    pub dataset: Option<&'a DataSet>,
    pub store: &'a dyn FeatureStore,
    pub blobs: &'a Blobs,
    /// Scratch folder for raster layer images (kept until the render is done).
    pub work: &'a Path,
    /// Raster layer resolution (dots per inch on paper).
    pub image_dpi: f64,
    pub project_revision: i64,
    /// The on-screen basemap rendered for the frame (online, offline area or custom); when given
    /// it replaces the basemap of the installed data.
    pub basemap_image: Option<&'a super::BasemapImage>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneInfo {
    pub layout: String,
    pub scale: f64,
    pub zoom: f64,
    pub bounds_wgs84: [f64; 4],
    pub attribution: Vec<String>,
    pub layers: Vec<String>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
    pub features: usize,
    pub project_revision: i64,
    pub data_set: String,
}

struct Frame {
    bounds: [f64; 4],
    mpp_mm: f64,
    zoom: f64,
}

/// Visible layers of the layer tree in draw order (bottom first).
fn draw_order(nodes: &[Value]) -> Vec<Value> {
    fn walk(nodes: &[Value], visible: bool, out: &mut Vec<Value>) {
        for n in nodes {
            let v = visible && n["visible"].as_bool().unwrap_or(true);
            if n["kind"] == "group" {
                walk(n["children"].as_array().map(Vec::as_slice).unwrap_or(&[]), v, out);
            } else if v {
                out.push(n.clone());
            }
        }
    }
    let mut out = Vec::new();
    walk(nodes, true, &mut out);
    out.reverse();
    out
}

fn layout_of<'v>(doc: &'v Value, id: &str) -> Result<&'v Value> {
    doc["layouts"]
        .as_array()
        .and_then(|a| a.iter().find(|l| l["id"] == id))
        .ok_or_else(|| anyhow!("the project has no print layout “{id}”"))
}

fn element_rect(el: &Value, page: (f64, f64)) -> Rect {
    let (x, y, w, h) = (
        el["xMm"].as_f64().unwrap_or(0.0),
        el["yMm"].as_f64().unwrap_or(0.0),
        el["wMm"].as_f64().unwrap_or(10.0),
        el["hMm"].as_f64().unwrap_or(10.0),
    );
    let (px, py) = match el["anchor"].as_str().unwrap_or("topLeft") {
        "topRight" => (page.0 - x - w, y),
        "bottomLeft" => (x, page.1 - y - h),
        "bottomRight" => (page.0 - x - w, page.1 - y - h),
        _ => (x, y),
    };
    Rect { x_mm: px, y_mm: py, w_mm: w, h_mm: h }
}

fn to_merc_parts(g: &Geometry, out: &mut Vec<Vec<[f64; 2]>>, tol: f64) {
    let n = g.geometry_count();
    if n > 0 {
        for i in 0..n {
            to_merc_parts(&g.get_geometry(i), out, tol);
        }
        return;
    }
    let point_count = g.point_count();
    let mut part: Vec<[f64; 2]> = Vec::with_capacity(point_count);
    for i in 0..point_count {
        let (x, y, _) = g.get_point(i as i32);
        let p = merc(x, y);
        // Drop vertices closer than the tolerance (0.1 mm on paper) to the last kept one.
        if let Some(l) = part.last()
            && (p[0] - l[0]).abs() < tol
            && (p[1] - l[1]).abs() < tol
            && i + 1 != point_count
        {
            continue;
        }
        part.push(p);
    }
    if !part.is_empty() {
        out.push(part);
    }
}

fn kind_of(g: &Geometry) -> &'static str {
    let t = crate::geom::geometry_type_name(g).to_ascii_lowercase();
    if t.contains("polygon") {
        "polygon"
    } else if t.contains("line") {
        "line"
    } else {
        "point"
    }
}

fn label_anchor(g: &Geometry, kind: &str) -> Option<[f64; 2]> {
    let p = match kind {
        "polygon" => crate::geom::point_on_surface(g).ok()?,
        "line" => {
            // Middle vertex of the longest part.
            let mut best: Option<Geometry> = None;
            let mut len = -1.0;
            let n = g.geometry_count();
            let parts: Vec<Geometry> =
                if n > 0 { (0..n).map(|i| g.get_geometry(i).clone()).collect() } else { vec![g.clone()] };
            for part in parts {
                let l = part.length();
                if l > len {
                    len = l;
                    best = Some(part);
                }
            }
            let b = best?;
            let (x, y, _) = b.get_point((b.point_count() / 2) as i32);
            return Some(merc(x, y));
        }
        _ => g.clone(),
    };
    let (x, y, _) = p.get_point(0);
    Some(merc(x, y))
}

struct VectorJob<'a> {
    name: String,
    src: Source<'a>,
    style: LayerStyle,
    fallback: String,
    opacity: f64,
    filter: Option<expr::Expr>,
    title_attr: Option<String>,
    rank: i64,
}

/// Shapes (and label candidates) of one vector layer.
fn vector_layer(
    job: &VectorJob,
    frame: &Frame,
    bbox: [f64; 4],
    labels: &mut Vec<LabelItem>,
    info: &mut SceneInfo,
    work: &Path,
) -> Result<Vec<SceneLayer>> {
    let r = job.style.renderer.as_ref();
    let graded = r.is_some_and(|r| r.r#type != "single");
    let tol = frame.mpp_mm * 0.1;
    let label = job.style.label.clone().or_else(|| {
        (job.style.labels == Some(true))
            .then(|| {
                job.title_attr.as_ref().map(|t| super::style::LabelStyle {
                    expression: format!("{{{t}}}"),
                    ..Default::default()
                })
            })
            .flatten()
    });
    let label_on = label.as_ref().is_some_and(|l| {
        l.min_zoom.is_none_or(|m| frame.zoom >= m) && l.max_zoom.is_none_or(|m| frame.zoom < m)
    });
    let label_parts = label.as_ref().filter(|_| label_on).map(|l| parse_template(&l.expression));
    // A solid layer with no filter only needs the attributes referenced by its active label.
    let fields = (job.filter.is_none() && r.is_none_or(|r| r.r#type == "single")).then(|| {
        label_parts
            .iter()
            .flatten()
            .filter_map(|part| match part {
                Part::Field(name) => Some(name.as_str()),
                Part::Text(_) => None,
            })
            .collect()
    });
    let heat = r.is_some_and(|r| r.r#type == "heatmap");
    let mut shapes = Vec::new();
    let mut heat_pts: Vec<([f64; 2], f64)> = Vec::new();
    let empty = expr::GeomValues::default();
    let mut too_many = false;
    job.src.scan_fields(Some(bbox), true, fields.as_ref(), &mut |fid, p, g| {
        let Some(g) = g else { return Ok(true) };
        if let Some(e) = &job.filter
            && expr::eval(e, &expr::Row { fid, props: p, geom: &empty })? != Value::Bool(true)
        {
            return Ok(true);
        }
        let kind = kind_of(g);
        if heat {
            if kind == "point" {
                let (x, y, _) = g.get_point(0);
                let w = r
                    .and_then(|r| r.weight_field.as_ref())
                    .and_then(|f| p.get(f))
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0)
                    .max(0.0);
                heat_pts.push((merc(x, y), w));
            }
            return Ok(true);
        }
        let Some(color) = feature_color(r, p, &job.fallback, Some(frame.zoom)) else { return Ok(true) };
        let rule = r.filter(|r| r.r#type == "rules").and_then(|r| matching_rule(r, p, Some(frame.zoom)));
        let mut parts = Vec::new();
        to_merc_parts(g, &mut parts, tol);
        if parts.is_empty() {
            return Ok(true);
        }
        let shape = match kind {
            "polygon" => Shape {
                kind: "polygon".into(),
                parts,
                fill: Some(rgba(&color, if graded { 0.85 } else { 0.7 })),
                stroke: Some(rgba(
                    rule.and_then(|x| x.outline_color.as_deref())
                        .or(job.style.outline_color.as_deref())
                        .unwrap_or(if graded { "#ffffff" } else { &color }),
                    1.0,
                )),
                width_mm: 0.15,
                radius_mm: 0.0,
                dash_mm: vec![],
            },
            "line" => Shape {
                kind: "line".into(),
                parts,
                fill: None,
                stroke: Some(rgba(&color, 1.0)),
                width_mm: rule.and_then(|x| x.width).or(job.style.width).unwrap_or(2.5) * PX_MM,
                radius_mm: 0.0,
                dash_mm: vec![],
            },
            _ => Shape {
                kind: "point".into(),
                parts,
                fill: Some(rgba(&color, 1.0)),
                stroke: Some([1.0, 1.0, 1.0, 1.0]),
                width_mm: 0.3,
                radius_mm: rule.and_then(|x| x.radius).or(job.style.radius).unwrap_or(5.0) * PX_MM,
                dash_mm: vec![],
            },
        };
        shapes.push(shape);
        if let (Some(l), Some(parts)) = (&label, &label_parts)
            && let Some(text) = label_from_parts(parts, p)
            && let Some(at) = label_anchor(g, kind)
        {
            labels.push(LabelItem {
                text,
                x: at[0],
                y: at[1],
                size_pt: l.size_pt.unwrap_or(9.0) * 0.8,
                color: rgba(l.color.as_deref().unwrap_or("#222222"), 1.0),
                halo: rgba(l.halo_color.as_deref().unwrap_or("#ffffff"), 0.9),
                priority: job.rank * 10_000_000 + (fid % 10_000_000),
                anchor: if kind == "point" { "point".into() } else { "center".into() },
                allow_overlap: l.allow_overlap == Some(true),
            });
        }
        if shapes.len() > MAX_SHAPES {
            too_many = true;
            return Ok(false);
        }
        Ok(true)
    })?;
    if too_many {
        bail!(
            "{} has more than {MAX_SHAPES} features in the printed area; choose a larger scale (a smaller area)",
            job.name
        );
    }
    info.features += shapes.len() + heat_pts.len();
    if heat {
        let Some(r) = r else { return Ok(vec![]) };
        return Ok(heatmap_image(&heat_pts, r, frame, work, &job.name, job.opacity)?.into_iter().collect());
    }
    Ok(vec![SceneLayer::Shapes { shapes, opacity: job.opacity, name: job.name.clone() }])
}

/// Kernel density on paper (0.25 mm cells, Gaussian with the map radius), coloured with the
/// ramp; transparent where there are no points.
fn heatmap_image(
    pts: &[([f64; 2], f64)],
    r: &super::style::Renderer,
    frame: &Frame,
    work: &Path,
    name: &str,
    opacity: f64,
) -> Result<Option<SceneLayer>> {
    if pts.is_empty() {
        return Ok(None);
    }
    let cell_mm = 0.25;
    let res = frame.mpp_mm * cell_mm;
    let b = frame.bounds;
    let (w, h) = (((b[2] - b[0]) / res).ceil() as usize, ((b[3] - b[1]) / res).ceil() as usize);
    if w * h > 40_000_000 {
        bail!("{name}: the heat map would be too large for this page");
    }
    let radius_mm = r.radius_px.unwrap_or(20.0) * PX_MM;
    let sigma = radius_mm / 2.0 / cell_mm;
    let reach = (sigma * 3.0).ceil() as isize;
    let mut grid = vec![0f32; w * h];
    for (p, wt) in pts {
        let cx = ((p[0] - b[0]) / res) as isize;
        let cy = ((b[3] - p[1]) / res) as isize;
        for dy in -reach..=reach {
            let y = cy + dy;
            if y < 0 || y >= h as isize {
                continue;
            }
            for dx in -reach..=reach {
                let x = cx + dx;
                if x < 0 || x >= w as isize {
                    continue;
                }
                let d2 = (dx * dx + dy * dy) as f64;
                grid[y as usize * w + x as usize] += (wt * (-d2 / (2.0 * sigma * sigma)).exp()) as f32;
            }
        }
    }
    let max =
        grid.iter().cloned().fold(0f32, f32::max).max(1e-9) / r.intensity.unwrap_or(1.0).max(0.1) as f32;
    let ramp: Vec<Rgba> =
        ramp_colors(r.ramp.as_deref().unwrap_or("magma"), 6).iter().map(|c| rgba(c, 1.0)).collect();
    let mut out = vec![0u8; w * h * 4];
    for (i, v) in grid.iter().enumerate() {
        let t = (*v / max).clamp(0.0, 1.0) as f64;
        if t < 0.02 {
            continue;
        }
        let pos = t * (ramp.len() - 1) as f64;
        let (a, bb) = (pos.floor() as usize, (pos.floor() as usize + 1).min(ramp.len() - 1));
        let f = pos - a as f64;
        for k in 0..3 {
            out[i * 4 + k] = ((ramp[a][k] + (ramp[bb][k] - ramp[a][k]) * f) * 255.0).round() as u8;
        }
        out[i * 4 + 3] = (t.min(1.0) * 230.0) as u8;
    }
    let png = write_png(work, &format!("heat-{}", sanitize(name)), w, h, &out)?;
    Ok(Some(SceneLayer::Image {
        png,
        bounds: [b[0], b[3] - h as f64 * res, b[0] + w as f64 * res, b[3]],
        opacity,
        name: name.into(),
    }))
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(40).collect()
}

fn write_png(work: &Path, stem: &str, w: usize, h: usize, rgba: &[u8]) -> Result<PathBuf> {
    std::fs::create_dir_all(work)?;
    let path = work.join(format!("{stem}-{}.png", ulid::Ulid::generate()));
    let mem = DriverManager::get_driver_by_name("MEM")?;
    let ds = mem.create_with_band_type::<u8, _>("", w, h, 4)?;
    for c in 0..4 {
        let plane: Vec<u8> = (0..w * h).map(|i| rgba[i * 4 + c]).collect();
        let mut buf = Buffer::new((w, h), plane);
        ds.rasterband(c + 1)?.write((0, 0), (w, h), &mut buf)?;
    }
    let png = DriverManager::get_driver_by_name("PNG")?;
    ds.create_copy(&png, &path, &RasterCreationOptions::new())?;
    Ok(path)
}

/// Compose a raster PMTiles source over the frame at about `res` m/px.
fn pmtiles_image(
    path: &Path,
    frame: &Frame,
    res: f64,
    work: &Path,
    name: &str,
    opacity: f64,
) -> Result<Option<SceneLayer>> {
    let mut rd = pmtiles::Reader::open(path)?;
    let (zmin, zmax) = (rd.header.min_zoom, rd.header.max_zoom);
    let mut z = ((2.0 * ORIGIN / (256.0 * res)).log2().ceil().max(0.0) as u8).clamp(zmin, zmax);
    let b = frame.bounds;
    let tile = |z: u8, x: f64, y: f64| {
        let n = (1u64 << z) as f64;
        (
            ((x + ORIGIN) / (2.0 * ORIGIN) * n).floor().clamp(0.0, n - 1.0) as u32,
            ((ORIGIN - y) / (2.0 * ORIGIN) * n).floor().clamp(0.0, n - 1.0) as u32,
        )
    };
    let (mut x0, mut y0, mut x1, mut y1);
    loop {
        (x0, y0) = tile(z, b[0], b[3]);
        (x1, y1) = tile(z, b[2], b[1]);
        let (tw, th) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
        if tw * th <= 400 || z <= zmin {
            break;
        }
        z -= 1;
    }
    let (tw, th) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
    let (w, h) = (tw * 256, th * 256);
    let mut img = vec![0u8; w * h * 4];
    let mut any = false;
    for ty in y0..=y1 {
        for tx in x0..=x1 {
            let Some(bytes) = rd.tile(z, tx, ty)? else { continue };
            let bytes = if rd.header.tile_compression > 1 {
                pmtiles::decompress(rd.header.tile_compression, &bytes)?
            } else {
                bytes
            };
            let vsi = format!("/vsimem/solvor-print-{}", ulid::Ulid::generate());
            gdal::vsi::create_mem_file(&vsi, bytes)?;
            let ds = gdal::Dataset::open(&vsi);
            let ds = match ds {
                Ok(d) => d,
                Err(_) => {
                    let _ = gdal::vsi::unlink_mem_file(&vsi);
                    continue;
                }
            };
            let (dw, dh) = ds.raster_size();
            let nb = ds.raster_count();
            let mut planes = Vec::new();
            for bi in 1..=nb.min(4) {
                planes.push(
                    ds.rasterband(bi)?.read_as::<u8>((0, 0), (dw, dh), (256, 256), None)?.data().to_vec(),
                );
            }
            drop(ds);
            let _ = gdal::vsi::unlink_mem_file(&vsi);
            any = true;
            let (ox, oy) = ((tx - x0) as usize * 256, (ty - y0) as usize * 256);
            for r in 0..256 {
                for c in 0..256 {
                    let i = r * 256 + c;
                    let o = ((oy + r) * w + ox + c) * 4;
                    let (rr, gg, bb2) = if planes.len() >= 3 {
                        (planes[0][i], planes[1][i], planes[2][i])
                    } else {
                        (planes[0][i], planes[0][i], planes[0][i])
                    };
                    let a = if planes.len() == 4 {
                        planes[3][i]
                    } else if planes.len() == 2 {
                        planes[1][i]
                    } else {
                        255
                    };
                    img[o..o + 4].copy_from_slice(&[rr, gg, bb2, a]);
                }
            }
        }
    }
    if !any {
        return Ok(None);
    }
    let n = (1u64 << z) as f64;
    let span = 2.0 * ORIGIN / n;
    let bounds = [
        -ORIGIN + x0 as f64 * span,
        ORIGIN - (y1 + 1) as f64 * span,
        -ORIGIN + (x1 + 1) as f64 * span,
        ORIGIN - y0 as f64 * span,
    ];
    let png = write_png(work, &sanitize(name), w, h, &img)?;
    Ok(Some(SceneLayer::Image { png, bounds, opacity, name: name.into() }))
}

/// Street basemap from the data set's feature store, styled like the map's street basemap.
fn street_basemap(
    ds: &DataSet,
    frame: &Frame,
    bbox: [f64; 4],
    scale: f64,
    info: &mut SceneInfo,
) -> Result<Vec<SceneLayer>> {
    let gpkg = ds.catalog["datasets"]
        .as_array()
        .and_then(|a| a.iter().find_map(|d| d["features"]["path"].as_str()))
        .and_then(|p| ds.file(p).map(|f| f.0));
    let Some(gpkg) = gpkg else { return Ok(vec![]) };
    let layers = read_street_layers(&gpkg, bbox, frame.mpp_mm * 0.1, scale)?;
    for layer in &layers {
        if let SceneLayer::Shapes { shapes, .. } = layer {
            info.features += shapes.len();
        }
    }
    Ok(layers)
}

fn read_street_layers(gpkg: &Path, bbox: [f64; 4], tol: f64, scale: f64) -> Result<Vec<SceneLayer>> {
    let fields = ["class"].into_iter().collect();
    let layer = |name: &str, style: &dyn Fn(&Map<String, Value>) -> Shape| -> Result<SceneLayer> {
        let src = Source::File { path: gpkg.to_owned(), layer: name.into() };
        let mut shapes = Vec::new();
        src.scan_fields(Some(bbox), true, Some(&fields), &mut |_, p, g| {
            let Some(g) = g else { return Ok(true) };
            let mut shape = style(p);
            to_merc_parts(g, &mut shape.parts, tol);
            if !shape.parts.is_empty() {
                shapes.push(shape);
            }
            Ok(shapes.len() < MAX_SHAPES)
        })?;
        Ok(SceneLayer::Shapes { shapes, opacity: 1.0, name: format!("basemap {name}") })
    };
    let poly = |c: &str| Shape {
        kind: "polygon".into(),
        parts: vec![],
        fill: Some(rgba(c, 0.9)),
        stroke: None,
        width_mm: 0.0,
        radius_mm: 0.0,
        dash_mm: vec![],
    };
    let line = |c: &str, w: f64| Shape {
        kind: "line".into(),
        parts: vec![],
        fill: None,
        stroke: Some(rgba(c, 1.0)),
        width_mm: w,
        radius_mm: 0.0,
        dash_mm: vec![],
    };
    // Road widths shrink with scale (mm on paper).
    let k = (10_000.0 / scale).clamp(0.25, 2.0);
    let landuse = |p: &Map<String, Value>| {
        let c = match p.get("class").and_then(Value::as_str).unwrap_or("") {
            "park" | "garden" | "grass" | "grassland" | "recreation_ground" | "meadow" | "village_green"
            | "common" | "pitch" | "playground" => "#cfe6bd",
            "wood" | "forest" | "scrub" | "nature_reserve" => "#b5d6a2",
            "farmland" | "farmyard" | "orchard" | "greenhouse_horticulture" => "#ece7cd",
            "industrial" | "railway" | "commercial" | "retail" => "#e7dfe3",
            "residential" => "#ece8e1",
            _ => "#e8e4dc",
        };
        poly(c)
    };
    let railways = |_: &Map<String, Value>| {
        let mut s = line("#9a9aa5", 0.3 * k);
        s.dash_mm = vec![1.0, 0.7];
        s
    };
    let roads = |p: &Map<String, Value>| {
        let c = p.get("class").and_then(Value::as_str).unwrap_or("");
        let (col, w) = match c {
            "motorway" | "trunk" | "primary" | "motorway_link" | "trunk_link" | "primary_link" => {
                ("#f2b84f", 1.2)
            }
            "secondary" | "tertiary" | "secondary_link" | "tertiary_link" => ("#ffffff", 0.95),
            "footway" | "cycleway" | "path" | "steps" | "track" | "pedestrian" => ("#cfc6b8", 0.25),
            _ => ("#ffffff", 0.6),
        };
        line(col, w * k)
    };
    let mut out = vec![
        layer("landuse", &landuse)?,
        layer("water", &|_| poly("#a8cbe8"))?,
        layer("waterways", &|_| line("#93bde2", 0.35 * k))?,
        layer("railways", &railways)?,
        layer("roads", &roads)?,
    ];
    if scale <= 25_000.0 {
        out.push(layer("buildings", &|_| {
            let mut s = poly("#ddd5cb");
            s.stroke = Some(rgba("#c8beb2", 1.0));
            s.width_mm = 0.08;
            s
        })?);
    }
    Ok(out)
}

fn place_labels(ds: &DataSet, bbox: [f64; 4], labels: &mut Vec<LabelItem>) -> Result<()> {
    let Some(gpkg) = ds.catalog["datasets"]
        .as_array()
        .and_then(|a| a.iter().find_map(|d| d["features"]["path"].as_str()))
        .and_then(|p| ds.file(p).map(|f| f.0))
    else {
        return Ok(());
    };
    let src = Source::File { path: gpkg, layer: "places".into() };
    let fields = ["name", "class"].into_iter().collect();
    src.scan_fields(Some(bbox), true, Some(&fields), &mut |fid, p, g| {
        let (Some(g), Some(name)) = (g, p.get("name").and_then(Value::as_str)) else { return Ok(true) };
        let size = match p.get("class").and_then(Value::as_str).unwrap_or("") {
            "city" | "town" => 12.0,
            "suburb" | "village" => 9.5,
            _ => 8.0,
        };
        let (x, y, _) = g.get_point(0);
        let at = merc(x, y);
        labels.push(LabelItem {
            text: name.into(),
            x: at[0],
            y: at[1],
            size_pt: size,
            color: [0.18, 0.18, 0.18, 1.0],
            halo: [1.0, 1.0, 1.0, 0.9],
            priority: 900_000_000_000 + fid % 10_000_000,
            anchor: "center".into(),
            allow_overlap: false,
        });
        Ok(true)
    })
}

/// Build the scene of a layout. Raster layer images go to `inputs.work`.
pub fn build_scene(inputs: &PrintInputs) -> Result<(MapScene, SceneInfo)> {
    let doc = inputs.doc;
    let lay = layout_of(doc, inputs.layout_id)?;
    let page_w = lay["page"]["widthMm"].as_f64().context("page width")?;
    let page_h = lay["page"]["heightMm"].as_f64().context("page height")?;
    let center = lay["map"]["center"].as_array().context("map centre")?;
    let (lon, lat) = (center[0].as_f64().unwrap_or(0.0), center[1].as_f64().unwrap_or(0.0));
    let scale = lay["map"]["scale"].as_f64().context("map scale")?;
    let bearing = lay["map"]["bearing"].as_f64().unwrap_or(0.0);
    let m: Vec<f64> = lay["map"]["margins"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_else(|| vec![15.0, 10.0, 15.0, 10.0]);
    let (mt, mr, mb, ml) = (m[0], m[1], m[2], m[3]);
    let frame_rect = Rect { x_mm: ml, y_mm: mt, w_mm: page_w - ml - mr, h_mm: page_h - mt - mb };
    if frame_rect.w_mm < 10.0 || frame_rect.h_mm < 10.0 {
        bail!("the map frame is too small for this page (check the margins)");
    }
    let mpp_mm = scale / 1000.0 / lat.to_radians().cos();
    let c = merc(lon, lat);
    let mut scene = MapScene {
        page: PageSpec {
            width_mm: page_w,
            height_mm: page_h,
            background: Some(rgba(lay["page"]["background"].as_str().unwrap_or("#ffffff"), 1.0)),
        },
        frame: frame_rect,
        center: c,
        mpp_mm,
        bearing_deg: bearing,
        layers: vec![],
        labels: vec![],
        elements: vec![],
        title: lay["name"].as_str().unwrap_or("Map").into(),
        digest: String::new(),
    };
    let wb = scene.world_bounds();
    let zoom = zoom_for_scale(scale, lat);
    let frame = Frame { bounds: wb, mpp_mm, zoom };
    let sw = unmerc(wb[0], wb[1]);
    let ne = unmerc(wb[2], wb[3]);
    let bbox = [sw[0], sw[1], ne[0], ne[1]];
    let mut info = SceneInfo {
        layout: inputs.layout_id.into(),
        scale,
        zoom,
        bounds_wgs84: bbox,
        project_revision: inputs.project_revision,
        data_set: inputs.dataset.map(|d| format!("{} {}", d.id(), d.version())).unwrap_or_default(),
        ..Default::default()
    };
    let mut attribution: BTreeMap<String, ()> = BTreeMap::new();
    let res_m = mpp_mm * 25.4 / inputs.image_dpi;
    // Basemap: the on-screen basemap rendered by the app, else the installed data's.
    if let Some(img) = inputs.basemap_image {
        use base64::Engine as _;
        let b64 = img.png.split_once("base64,").map(|(_, b)| b).unwrap_or(&img.png);
        let png = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .context("the basemap image is not valid base64")?;
        if png.len() > 64 << 20 || !png.starts_with(&[0x89, b'P', b'N', b'G']) {
            bail!("the basemap image must be a PNG under 64 MB");
        }
        let b = img.bounds;
        if !(b.iter().all(|v| v.is_finite()) && b[0] < b[2] && b[1] < b[3]) {
            bail!("the basemap image bounds are not a valid box");
        }
        let path = inputs.work.join("basemap-screen.png");
        std::fs::create_dir_all(inputs.work)?;
        std::fs::write(&path, &png)?;
        scene.layers.push(SceneLayer::Image {
            png: path,
            bounds: b,
            opacity: 1.0,
            name: img.name.clone().unwrap_or_else(|| "basemap".into()),
        });
        if let Some(a) = img.attribution.as_ref().filter(|a| !a.trim().is_empty()) {
            attribution.insert(a.clone(), ());
        }
    } else if let Some(ds) = inputs.dataset {
        let src_attr = |name: &str| ds.catalog["sources"][name]["attribution"].as_str().map(str::to_string);
        let src_path =
            |name: &str| ds.catalog["sources"][name]["path"].as_str().and_then(|p| ds.file(p).map(|f| f.0));
        // Print draws the basemap stored with the installed data. Online and custom basemaps
        // ("custom:<id>") are not printed yet: no basemap is drawn for a custom one.
        let bm = doc["basemap"].as_str().unwrap_or("street");
        let printable = !bm.starts_with("custom:");
        match if printable { bm } else { "none" } {
            "satellite" => {
                if let Some(p) = src_path("imagery")
                    && let Some(l) = pmtiles_image(&p, &frame, res_m, inputs.work, "imagery", 1.0)?
                {
                    scene.layers.push(l);
                    attribution.extend(src_attr("imagery").map(|a| (a, ())));
                }
            }
            "terrain" => {
                if let Some(p) = src_path("hillshade")
                    && let Some(l) = pmtiles_image(&p, &frame, res_m, inputs.work, "hillshade", 0.9)?
                {
                    scene.layers.push(l);
                    attribution.extend(src_attr("hillshade").map(|a| (a, ())));
                }
            }
            "none" => {}
            _ => {
                scene.layers.extend(street_basemap(ds, &frame, bbox, scale, &mut info)?);
                attribution
                    .insert(src_attr("osm").unwrap_or_else(|| "© OpenStreetMap contributors".into()), ());
            }
        }
        if printable && bm != "none" {
            place_labels(ds, bbox, &mut scene.labels)?;
            attribution.insert(src_attr("osm").unwrap_or_else(|| "© OpenStreetMap contributors".into()), ());
        }
    }
    // Project layers, bottom first.
    let order = draw_order(doc["layerTree"].as_array().map(Vec::as_slice).unwrap_or(&[]));
    let n = order.len() as i64;
    let mut legend_groups: Vec<(String, LegendGroup)> = Vec::new();
    for (i, l) in order.iter().enumerate() {
        let id = l["id"].as_str().unwrap_or("").to_string();
        let name = l["name"].as_str().unwrap_or("Layer").to_string();
        let opacity = l["opacity"].as_f64().unwrap_or(1.0);
        let style: LayerStyle = serde_json::from_value(l["style"].clone()).unwrap_or_default();
        let rank = n - i as i64; // top layers place labels first
        let src = &l["source"];
        if src.get("service").is_some() {
            info.skipped
                .push(format!("{name} (live map service: not exported; its terms of use are not known)"));
            continue;
        }
        if let Some(uid) = src["userDatasetId"].as_str() {
            let rec = match inputs.store.get(uid) {
                Ok(r) => r,
                Err(_) => {
                    info.skipped.push(format!("{name} (dataset no longer exists)"));
                    continue;
                }
            };
            if rec.kind == DatasetKind::Raster {
                let Some(ri) = rec.raster.as_ref() else { continue };
                let cog = inputs.blobs.path(&ri.sha256)?;
                let rs = raster::RenderStyle {
                    bands: style.bands.clone().unwrap_or_default(),
                    stretch: style.stretch.clone().unwrap_or_default(),
                    colormap: style.colormap.clone(),
                };
                let (w, h) =
                    (((wb[2] - wb[0]) / res_m).ceil() as usize, ((wb[3] - wb[1]) / res_m).ceil() as usize);
                if w * h > 60_000_000 {
                    bail!(
                        "{name}: the raster would be {w} × {h} px at this resolution; lower the export resolution"
                    );
                }
                if let Some(px) = raster::render_window_rgba(&cog, ri, [wb[0], wb[3]], res_m, w, h, &rs)? {
                    let png = write_png(inputs.work, &sanitize(&name), w, h, &px)?;
                    scene.layers.push(SceneLayer::Image {
                        png,
                        bounds: [wb[0], wb[3] - h as f64 * res_m, wb[0] + w as f64 * res_m, wb[3]],
                        opacity,
                        name: name.clone(),
                    });
                    info.layers.push(name.clone());
                }
                if let Some(a) = rec.source["attribution"].as_str().map(str::to_string) {
                    attribution.insert(a, ());
                }
                continue;
            }
            let filter = l["filter"]
                .as_str()
                .filter(|f| !f.trim().is_empty())
                .map(|f| expr::parse_checked(f, &rec.fields))
                .transpose()?;
            let job = VectorJob {
                name: name.clone(),
                src: Source::Store(inputs.store, &rec),
                fallback: style.color.clone().unwrap_or_else(|| color_for(&id).into()),
                style: style.clone(),
                opacity,
                filter,
                title_attr: None,
                rank,
            };
            scene.layers.extend(vector_layer(&job, &frame, bbox, &mut scene.labels, &mut info, inputs.work)?);
            info.layers.push(name.clone());
            legend_groups.push((
                id,
                LegendGroup {
                    title: name.clone(),
                    items: legend_items(&style, &name, &rec.geometry_type, &job.fallback),
                },
            ));
            if let Some(a) = rec.source["attribution"].as_str().map(str::to_string) {
                attribution.insert(a, ());
            }
            continue;
        }
        let Some(lid) = src["datasetLogicalId"].as_str() else { continue };
        let Some(ds) = inputs.dataset else {
            info.skipped.push(format!("{name} (no data set installed)"));
            continue;
        };
        let Some(d) = ds.dataset(lid) else {
            info.skipped.push(format!("{name} (not in the installed data set)"));
            continue;
        };
        if let Some(a) = d["attribution"].as_str() {
            attribution.insert(a.into(), ());
        }
        if d["kind"] == "raster" {
            let srcname = d["tiles"]["source"].as_str().unwrap_or("");
            if let Some(p) =
                ds.catalog["sources"][srcname]["path"].as_str().and_then(|p| ds.file(p).map(|f| f.0))
                && let Some(img) = pmtiles_image(&p, &frame, res_m, inputs.work, &name, opacity)?
            {
                scene.layers.push(img);
                info.layers.push(name.clone());
            }
            continue;
        }
        let (Some(fpath), Some(flayer)) = (d["features"]["path"].as_str(), d["features"]["layer"].as_str())
        else {
            info.skipped.push(format!("{name} (no features to print)"));
            continue;
        };
        let Some((gpkg, ..)) = ds.file(fpath) else { continue };
        let fields: Vec<crate::model::FieldDef> = d["attributes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some(crate::model::FieldDef {
                    name: a["name"].as_str()?.into(),
                    ty: match a["type"].as_str()? {
                        "integer" => crate::model::FieldType::Integer,
                        "real" => crate::model::FieldType::Real,
                        _ => crate::model::FieldType::Text,
                    },
                })
            })
            .collect();
        let filter = l["filter"]
            .as_str()
            .filter(|f| !f.trim().is_empty())
            .map(|f| expr::parse_checked(f, &fields))
            .transpose()?;
        let default_style: LayerStyle = serde_json::from_value(d["defaultStyle"].clone()).unwrap_or_default();
        let merged = LayerStyle {
            color: style.color.clone().or(default_style.color.clone()),
            outline_color: style.outline_color.clone().or(default_style.outline_color.clone()),
            width: style.width.or(default_style.width),
            radius: style.radius.or(default_style.radius),
            labels: style.labels.or(default_style.labels),
            ..style.clone()
        };
        let fallback = merged.color.clone().unwrap_or_else(|| "#3388cc".into());
        let job = VectorJob {
            name: name.clone(),
            src: Source::File { path: gpkg, layer: flayer.into() },
            style: merged.clone(),
            fallback: fallback.clone(),
            opacity,
            filter,
            title_attr: d["titleAttribute"].as_str().map(str::to_string),
            rank,
        };
        scene.layers.extend(vector_layer(&job, &frame, bbox, &mut scene.labels, &mut info, inputs.work)?);
        info.layers.push(name.clone());
        legend_groups.push((
            id,
            LegendGroup {
                title: name.clone(),
                items: legend_items(&merged, &name, d["geometryType"].as_str().unwrap_or("point"), &fallback),
            },
        ));
    }
    info.attribution = attribution.into_keys().collect();
    // Page elements.
    for el in lay["elements"].as_array().into_iter().flatten() {
        let rect = element_rect(el, (page_w, page_h));
        let size = el["sizePt"].as_f64();
        let text = el["text"].as_str().unwrap_or("").to_string();
        scene.elements.push(match el["type"].as_str().unwrap_or("text") {
            "title" => Element::Text {
                rect,
                text: if text.is_empty() { scene.title.clone() } else { text },
                size_pt: size.unwrap_or(18.0),
                align: "left".into(),
                color: [0.05, 0.05, 0.05, 1.0],
            },
            "legend" => {
                let wanted: Vec<String> = el["layers"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                // Top layer first, like the layer list.
                let groups: Vec<LegendGroup> = legend_groups
                    .iter()
                    .rev()
                    .filter(|(id, _)| wanted.is_empty() || wanted.contains(id))
                    .map(|(_, g)| g.clone())
                    .collect();
                Element::Legend {
                    rect,
                    title: if text.is_empty() { "Legend".into() } else { text },
                    groups,
                    size_pt: size.unwrap_or(8.0),
                }
            }
            "northArrow" => Element::NorthArrow { rect },
            "scaleBar" => Element::ScaleBar {
                rect,
                units: el["units"].as_str().unwrap_or("metric").into(),
                size_pt: size.unwrap_or(7.0),
            },
            "attribution" => Element::Text {
                rect,
                text: if text.is_empty() {
                    format!("Sources: {}", info.attribution.join(" · "))
                } else {
                    text
                },
                size_pt: size.unwrap_or(6.5),
                align: "left".into(),
                color: [0.25, 0.25, 0.25, 1.0],
            },
            "annotation" => Element::Annotation {
                rect,
                text,
                size_pt: size.unwrap_or(8.0),
                target: match (el["lon"].as_f64(), el["lat"].as_f64()) {
                    (Some(lo), Some(la)) => Some(merc(lo, la)),
                    _ => None,
                },
            },
            _ => Element::Text {
                rect,
                text,
                size_pt: size.unwrap_or(9.0),
                align: "left".into(),
                color: [0.1, 0.1, 0.1, 1.0],
            },
        });
    }
    if !info.skipped.is_empty() {
        info.warnings.push(format!("Not exported: {}", info.skipped.join("; ")));
    }
    scene.digest = scene_digest(&scene)?;
    Ok((scene, info))
}

fn legend_items(st: &LayerStyle, name: &str, geometry: &str, fallback: &str) -> Vec<LegendItem> {
    legend_entries(st.renderer.as_ref(), name, geometry, fallback)
        .into_iter()
        .map(|e| LegendItem {
            label: e.label,
            swatch: e.swatch,
            color: rgba(&e.color, 1.0),
            outline: e.outline.as_deref().map(|o| rgba(o, 1.0)),
            ramp: e.ramp.iter().map(|c| rgba(c, 1.0)).collect(),
        })
        .collect()
}

const PALETTE: [&str; 8] =
    ["#d1495b", "#2e86ab", "#3c9d5d", "#8e5fb5", "#e08e0b", "#00798c", "#c45ab3", "#6c757d"];

/// Same default colour as the map (`colorFor` in style.ts).
pub fn color_for(id: &str) -> &'static str {
    let mut h: u32 = 0;
    for c in id.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(c as u32);
    }
    PALETTE[(h % PALETTE.len() as u32) as usize]
}

/// Digest of the scene content: geometry, styles, text and the bytes of every image.
pub fn scene_digest(scene: &MapScene) -> Result<String> {
    let mut hash = Sha256::new();
    let mut normalized;
    let scene = if scene.digest.is_empty()
        && scene.layers.iter().all(|layer| matches!(layer, SceneLayer::Shapes { .. }))
    {
        scene
    } else {
        normalized = scene.clone();
        normalized.digest.clear();
        for layer in &mut normalized.layers {
            if let SceneLayer::Image { png, .. } = layer {
                io::copy(&mut File::open(&*png)?, &mut hash)?;
                *png = PathBuf::from("image");
            }
        }
        &normalized
    };
    // Buffer the serializer's small writes without allocating the scene's entire JSON document.
    let mut writer = BufWriter::with_capacity(64 * 1024, hash);
    serde_json::to_writer(&mut writer, scene)?;
    let hash = writer.into_inner().map_err(|err| err.into_error())?;
    Ok(hex::encode(hash.finalize()))
}
