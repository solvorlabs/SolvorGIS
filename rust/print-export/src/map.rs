//! Map scene and renderer for print layouts (decision 0022).
//!
//! A [`MapScene`] is fully resolved: rasters as RGBA PNG files with their EPSG:3857 bounds,
//! vector features as styled shapes in EPSG:3857, label candidates and page elements. The
//! preview and every export render the same scene, so they cannot disagree.
//!
//! * **Page and frame.** Page size in mm; the map frame is a rectangle on the page. The map is
//!   drawn with `center` (EPSG:3857 m) at the frame centre, `mpp_mm` projected metres per page
//!   millimetre and `bearing_deg` (MapLibre convention: the frame top faces that bearing).
//! * **Labels.** Placed after all layers, in priority order (then input order), each one only if
//!   its box stays inside the frame and does not overlap a placed label (unless it allows
//!   overlap). The order is deterministic, so every output places the same labels.
//! * **Fonts.** One pinned face (Noto Sans Regular, OFL) embedded in the binary.
//! * **Outputs.** PDF and SVG keep vectors (PDF embeds a font subset; SVG text becomes glyph
//!   outlines); PNG/JPEG render in 256-row bands at the requested DPI; `render_frame_rows`
//!   renders only the frame (no page decorations) for georeferenced GeoTIFF.

use std::{
    borrow::Borrow,
    cell::RefCell,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use cairo::{Context, Format, ImageSurface};
use serde::{Deserialize, Serialize};

use crate::{MM_PER_INCH, PT_PER_MM, Rect};

pub const FONT: &[u8] = include_bytes!("../../../fixtures/small/fonts/NotoSans-Regular.ttf");
/// Largest raster output side (pixels) and area (megapixels).
pub const MAX_SIDE: u32 = 20_000;
pub const MAX_MEGAPIXELS: f64 = 250.0;

pub type Rgba = [f64; 4];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PageSpec {
    pub width_mm: f64,
    pub height_mm: f64,
    /// None = transparent (PNG and GeoTIFF keep alpha; JPEG uses white).
    pub background: Option<Rgba>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum SceneLayer {
    Image { png: PathBuf, bounds: [f64; 4], opacity: f64, name: String },
    Shapes { shapes: Vec<Shape>, opacity: f64, name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Shape {
    /// polygon | line | point
    pub kind: String,
    /// Polygon rings (even-odd fill), line parts or one point, in EPSG:3857.
    pub parts: Vec<Vec<[f64; 2]>>,
    pub fill: Option<Rgba>,
    pub stroke: Option<Rgba>,
    pub width_mm: f64,
    pub radius_mm: f64,
    #[serde(default)]
    pub dash_mm: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LabelItem {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub size_pt: f64,
    pub color: Rgba,
    pub halo: Rgba,
    /// Lower first.
    pub priority: i64,
    /// point (below the anchor) | center
    pub anchor: String,
    pub allow_overlap: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LegendItem {
    pub label: String,
    /// fill | line | point | ramp
    pub swatch: String,
    pub color: Rgba,
    pub outline: Option<Rgba>,
    #[serde(default)]
    pub ramp: Vec<Rgba>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LegendGroup {
    pub title: String,
    pub items: Vec<LegendItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum Element {
    Text { rect: Rect, text: String, size_pt: f64, align: String, color: Rgba },
    Legend { rect: Rect, title: String, groups: Vec<LegendGroup>, size_pt: f64 },
    NorthArrow { rect: Rect },
    ScaleBar { rect: Rect, units: String, size_pt: f64 },
    Annotation { rect: Rect, text: String, size_pt: f64, target: Option<[f64; 2]> },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MapScene {
    pub page: PageSpec,
    pub frame: Rect,
    pub center: [f64; 2],
    pub mpp_mm: f64,
    pub bearing_deg: f64,
    pub layers: Vec<SceneLayer>,
    pub labels: Vec<LabelItem>,
    pub elements: Vec<Element>,
    pub title: String,
    /// Content digest of the scene (written into PDF metadata and the export report).
    #[serde(default)]
    pub digest: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RenderReport {
    pub labels_placed: usize,
    pub labels_skipped: usize,
    pub legend_truncated: bool,
    pub shapes: usize,
    pub images: usize,
    pub scale_bar: Option<String>,
}

pub struct Fonts {
    pub face: cairo::FontFace,
}

thread_local! {
    static PRINT_FONT: RefCell<Option<cairo::FontFace>> = const { RefCell::new(None) };
}

impl Fonts {
    pub fn load() -> Result<Self> {
        PRINT_FONT.with(|cached| {
            let mut cached = cached.borrow_mut();
            if let Some(face) = cached.as_ref() {
                return Ok(Self { face: face.clone() });
            }
            let lib = freetype::Library::init().context("init FreeType")?;
            let ft = lib.new_memory_face(FONT.to_vec(), 0).context("load the embedded font")?;
            // Cairo owns a reference to the FreeType face. Reusing it also reuses scaled glyphs.
            let face = cairo::FontFace::create_from_ft(&ft).context("cairo FT font face")?;
            *cached = Some(face.clone());
            Ok(Self { face })
        })
    }
}

struct Images(Vec<Option<ImageSurface>>);

impl Images {
    fn load(scene: &MapScene, keep_png: bool) -> Result<Self> {
        let mut v = Vec::new();
        for l in &scene.layers {
            v.push(match l {
                SceneLayer::Image { png, .. } => {
                    let image = load_image(png)?;
                    if !keep_png {
                        crate::discard_png_bytes(&image)?;
                    }
                    Some(image)
                }
                SceneLayer::Shapes { .. } => None,
            });
        }
        Ok(Self(v))
    }
}

fn load_image(path: &Path) -> Result<ImageSurface> {
    let mut file = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    ImageSurface::create_from_png(&mut file).context("decode raster layer PNG")
}

impl MapScene {
    /// Page position (mm) of an EPSG:3857 point.
    pub fn to_page(&self, x: f64, y: f64) -> (f64, f64) {
        self.page_projection()(x, y)
    }

    fn page_projection(&self) -> impl Fn(f64, f64) -> (f64, f64) + '_ {
        let b = self.bearing_deg.to_radians();
        let (cos, sin) = (b.cos(), b.sin());
        let page_x = self.frame.x_mm + self.frame.w_mm / 2.0;
        let page_y = self.frame.y_mm + self.frame.h_mm / 2.0;
        move |x, y| {
            let dx = (x - self.center[0]) / self.mpp_mm;
            let dy = (y - self.center[1]) / self.mpp_mm;
            let mx = dx * cos - dy * sin;
            let my = dx * sin + dy * cos;
            (page_x + mx, page_y - my)
        }
    }

    /// EPSG:3857 bounds covering the frame (rotated frames cover more).
    pub fn world_bounds(&self) -> [f64; 4] {
        let (hw, hh) = (self.frame.w_mm / 2.0 * self.mpp_mm, self.frame.h_mm / 2.0 * self.mpp_mm);
        let b = self.bearing_deg.to_radians();
        let (c, s) = (b.cos().abs(), b.sin().abs());
        let (ex, ey) = (hw * c + hh * s, hw * s + hh * c);
        [self.center[0] - ex, self.center[1] - ey, self.center[0] + ex, self.center[1] + ey]
    }

    fn world_matrix(&self, cr: &Context) {
        cr.translate(self.frame.x_mm + self.frame.w_mm / 2.0, self.frame.y_mm + self.frame.h_mm / 2.0);
        cr.rotate(-self.bearing_deg.to_radians());
        cr.scale(1.0 / self.mpp_mm, -1.0 / self.mpp_mm);
        cr.translate(-self.center[0], -self.center[1]);
    }

    /// Ground metres per page millimetre at the frame centre (Web Mercator scale factor).
    pub fn ground_m_per_mm(&self) -> f64 {
        let lat = (2.0 * (self.center[1] / 6_378_137.0).exp().atan() - std::f64::consts::FRAC_PI_2).max(-1.5);
        self.mpp_mm * lat.cos()
    }
}

fn set(cr: &Context, c: Rgba, opacity: f64) {
    cr.set_source_rgba(c[0], c[1], c[2], c[3] * opacity);
}

fn draw_layers(cr: &Context, scene: &MapScene, images: &Images, rep: &mut RenderReport) -> Result<()> {
    let project = scene.page_projection();
    for (i, layer) in scene.layers.iter().enumerate() {
        match layer {
            SceneLayer::Image { bounds, opacity, .. } => {
                let Some(img) = &images.0[i] else { continue };
                draw_image(cr, scene, img, *bounds, *opacity)?;
                rep.images += 1;
            }
            SceneLayer::Shapes { shapes, opacity, .. } => {
                draw_shapes(cr, shapes, *opacity, &project)?;
                rep.shapes += shapes.len();
            }
        }
    }
    Ok(())
}

fn draw_image(
    cr: &Context,
    scene: &MapScene,
    image: &ImageSurface,
    bounds: [f64; 4],
    opacity: f64,
) -> Result<()> {
    cr.save()?;
    scene.world_matrix(cr);
    cr.translate(bounds[0], bounds[3]);
    cr.scale(
        (bounds[2] - bounds[0]) / image.width() as f64,
        -(bounds[3] - bounds[1]) / image.height() as f64,
    );
    cr.set_source_surface(image, 0.0, 0.0)?;
    cr.source().set_filter(cairo::Filter::Good);
    cr.paint_with_alpha(opacity)?;
    cr.restore()?;
    Ok(())
}

fn draw_shapes(
    cr: &Context,
    shapes: &[Shape],
    opacity: f64,
    project: &impl Fn(f64, f64) -> (f64, f64),
) -> Result<()> {
    for s in shapes {
        if s.kind == "point" {
            let Some(p) = s.parts.first().and_then(|p| p.first()) else { continue };
            let (x, y) = project(p[0], p[1]);
            cr.new_path();
            cr.arc(x, y, s.radius_mm, 0.0, std::f64::consts::TAU);
            if let Some(f) = s.fill {
                set(cr, f, opacity);
                cr.fill_preserve()?;
            }
            if let Some(st) = s.stroke {
                set(cr, st, opacity);
                cr.set_line_width(s.width_mm);
                cr.stroke()?;
            }
            cr.new_path();
            continue;
        }
        cr.new_path();
        for part in &s.parts {
            let Some(first) = part.first() else { continue };
            let (x0, y0) = project(first[0], first[1]);
            cr.move_to(x0, y0);
            for p in &part[1..] {
                let (x, y) = project(p[0], p[1]);
                cr.line_to(x, y);
            }
            if s.kind == "polygon" {
                cr.close_path();
            }
        }
        if s.kind == "polygon"
            && let Some(f) = s.fill
        {
            cr.set_fill_rule(cairo::FillRule::EvenOdd);
            set(cr, f, opacity);
            cr.fill_preserve()?;
        }
        if let Some(st) = s.stroke {
            set(cr, st, opacity);
            cr.set_line_width(s.width_mm);
            cr.set_line_join(cairo::LineJoin::Round);
            cr.set_line_cap(cairo::LineCap::Round);
            if !s.dash_mm.is_empty() {
                cr.set_dash(&s.dash_mm, 0.0);
            }
            cr.stroke_preserve()?;
            cr.set_dash(&[], 0.0);
        }
        cr.new_path();
    }
    Ok(())
}

fn text_size_mm(pt: f64) -> f64 {
    pt / PT_PER_MM
}

fn halo_text(cr: &Context, text: &str, x: f64, y: f64, color: Rgba, halo: Rgba) -> Result<()> {
    cr.move_to(x, y);
    cr.text_path(text);
    cr.set_source_rgba(halo[0], halo[1], halo[2], halo[3]);
    cr.set_line_width(0.5);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.stroke()?;
    cr.move_to(x, y);
    cr.set_source_rgba(color[0], color[1], color[2], color[3]);
    cr.show_text(text)?;
    Ok(())
}

/// Deterministic greedy placement; returns (placed, skipped).
fn draw_labels(cr: &Context, scene: &MapScene, fonts: &Fonts) -> Result<(usize, usize)> {
    let f = scene.frame;
    cr.set_font_face(&fonts.face);
    let mut order: Vec<usize> = (0..scene.labels.len()).collect();
    order.sort_by_key(|i| (scene.labels[*i].priority, *i));
    let mut boxes: Vec<[f64; 4]> = Vec::new();
    let (mut placed, mut skipped) = (0, 0);
    for i in order {
        let l = &scene.labels[i];
        cr.set_font_size(text_size_mm(l.size_pt));
        let ext = cr.text_extents(&l.text)?;
        let (ax, ay) = scene.to_page(l.x, l.y);
        let w = ext.x_advance();
        let h = text_size_mm(l.size_pt);
        let (x, y) = if l.anchor == "point" {
            (ax - w / 2.0, ay + 1.2 + h * 0.8)
        } else {
            (ax - w / 2.0, ay + h * 0.35)
        };
        let pad = 0.4;
        let b = [x - pad, y - h * 0.8 - pad, x + w + pad, y + h * 0.25 + pad];
        let inside = b[0] >= f.x_mm && b[2] <= f.x_mm + f.w_mm && b[1] >= f.y_mm && b[3] <= f.y_mm + f.h_mm;
        let collides = !l.allow_overlap
            && boxes.iter().any(|o| b[0] < o[2] && b[2] > o[0] && b[1] < o[3] && b[3] > o[1]);
        if !inside || collides {
            skipped += 1;
            continue;
        }
        boxes.push(b);
        halo_text(cr, &l.text, x, y, l.color, l.halo)?;
        placed += 1;
    }
    Ok((placed, skipped))
}

fn nice_length(max_m: f64) -> f64 {
    let p = 10f64.powf(max_m.log10().floor());
    for m in [5.0, 2.0, 1.0] {
        if m * p <= max_m {
            return m * p;
        }
    }
    p
}

fn draw_elements(cr: &Context, scene: &MapScene, fonts: &Fonts, rep: &mut RenderReport) -> Result<()> {
    cr.set_font_face(&fonts.face);
    let ink: Rgba = [0.08, 0.08, 0.08, 1.0];
    for el in &scene.elements {
        match el {
            Element::Text { rect, text, size_pt, align, color } => {
                cr.set_font_size(text_size_mm(*size_pt));
                let line_h = text_size_mm(*size_pt) * 1.25;
                let mut y = rect.y_mm + text_size_mm(*size_pt);
                for line in wrap(cr, text, rect.w_mm)? {
                    if y > rect.y_mm + rect.h_mm + 0.01 {
                        break;
                    }
                    let w = cr.text_extents(&line)?.x_advance();
                    let x = match align.as_str() {
                        "center" => rect.x_mm + (rect.w_mm - w) / 2.0,
                        "right" => rect.x_mm + rect.w_mm - w,
                        _ => rect.x_mm,
                    };
                    cr.set_source_rgba(color[0], color[1], color[2], color[3]);
                    cr.move_to(x, y);
                    cr.show_text(&line)?;
                    y += line_h;
                }
            }
            Element::Legend { rect, title, groups, size_pt } => {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
                cr.rectangle(rect.x_mm, rect.y_mm, rect.w_mm, rect.h_mm);
                cr.fill()?;
                let fs = text_size_mm(*size_pt);
                let mut y = rect.y_mm + 2.0 + fs * 1.2;
                let x0 = rect.x_mm + 2.0;
                let bottom = rect.y_mm + rect.h_mm - 1.0;
                cr.set_source_rgba(ink[0], ink[1], ink[2], 1.0);
                cr.set_font_size(fs * 1.2);
                cr.move_to(x0, y);
                cr.show_text(title)?;
                y += fs * 1.6;
                'outer: for g in groups {
                    if y + fs > bottom {
                        rep.legend_truncated = true;
                        break;
                    }
                    cr.set_font_size(fs * 1.05);
                    cr.set_source_rgba(ink[0], ink[1], ink[2], 1.0);
                    cr.move_to(x0, y);
                    cr.show_text(&g.title)?;
                    y += fs * 1.45;
                    cr.set_font_size(fs);
                    for it in &g.items {
                        if y > bottom {
                            rep.legend_truncated = true;
                            break 'outer;
                        }
                        let (sw, sh) = (5.0, fs * 0.9);
                        let sy = y - sh;
                        match it.swatch.as_str() {
                            "line" => {
                                cr.set_source_rgba(it.color[0], it.color[1], it.color[2], it.color[3]);
                                cr.set_line_width(0.8);
                                cr.move_to(x0, sy + sh / 2.0);
                                cr.line_to(x0 + sw, sy + sh / 2.0);
                                cr.stroke()?;
                            }
                            "point" => {
                                cr.set_source_rgba(it.color[0], it.color[1], it.color[2], it.color[3]);
                                cr.arc(x0 + sw / 2.0, sy + sh / 2.0, sh / 2.5, 0.0, std::f64::consts::TAU);
                                cr.fill()?;
                            }
                            "ramp" => {
                                let n = it.ramp.len().max(1);
                                for (k, c) in it.ramp.iter().enumerate() {
                                    cr.set_source_rgba(c[0], c[1], c[2], c[3]);
                                    cr.rectangle(x0 + sw * k as f64 / n as f64, sy, sw / n as f64 + 0.01, sh);
                                    cr.fill()?;
                                }
                            }
                            _ => {
                                cr.set_source_rgba(it.color[0], it.color[1], it.color[2], it.color[3]);
                                cr.rectangle(x0, sy, sw, sh);
                                cr.fill()?;
                                let o = it.outline.unwrap_or([0.4, 0.4, 0.4, 1.0]);
                                cr.set_source_rgba(o[0], o[1], o[2], o[3]);
                                cr.set_line_width(0.15);
                                cr.rectangle(x0, sy, sw, sh);
                                cr.stroke()?;
                            }
                        }
                        cr.set_source_rgba(ink[0], ink[1], ink[2], 1.0);
                        cr.move_to(x0 + sw + 1.5, y - fs * 0.1);
                        cr.show_text(&it.label)?;
                        y += fs * 1.35;
                    }
                    y += fs * 0.4;
                }
                cr.set_source_rgba(0.3, 0.3, 0.3, 1.0);
                cr.set_line_width(0.2);
                cr.rectangle(rect.x_mm, rect.y_mm, rect.w_mm, rect.h_mm);
                cr.stroke()?;
            }
            Element::NorthArrow { rect } => {
                cr.save()?;
                let h = rect.h_mm.min(rect.w_mm * 2.0) * 0.75;
                cr.translate(rect.x_mm + rect.w_mm / 2.0, rect.y_mm + rect.h_mm / 2.0 + h * 0.08);
                cr.rotate(-scene.bearing_deg.to_radians());
                cr.move_to(0.0, -h / 2.0);
                cr.line_to(h * 0.22, h / 2.0);
                cr.line_to(0.0, h * 0.3);
                cr.close_path();
                cr.set_source_rgba(ink[0], ink[1], ink[2], 1.0);
                cr.fill()?;
                cr.move_to(0.0, -h / 2.0);
                cr.line_to(-h * 0.22, h / 2.0);
                cr.line_to(0.0, h * 0.3);
                cr.close_path();
                cr.set_line_width(0.25);
                cr.stroke()?;
                cr.set_font_size(h * 0.3);
                let e = cr.text_extents("N")?;
                cr.move_to(-e.width() / 2.0 - e.x_bearing(), -h / 2.0 - 0.8);
                cr.show_text("N")?;
                cr.restore()?;
            }
            Element::ScaleBar { rect, units, size_pt } => {
                let per_mm = scene.ground_m_per_mm();
                let unit_m = if units == "imperial" { 0.3048 } else { 1.0 };
                let max_units = rect.w_mm * 0.85 * per_mm / unit_m;
                let mut len = nice_length(max_units);
                let (label_unit, div) = if units == "imperial" {
                    if len >= 5280.0 {
                        len = nice_length(max_units / 5280.0) * 5280.0;
                        ("mi", 5280.0)
                    } else {
                        ("ft", 1.0)
                    }
                } else if len >= 1000.0 {
                    ("km", 1000.0)
                } else {
                    ("m", 1.0)
                };
                let bar_mm = len * unit_m / per_mm;
                let (x0, y0, bh) = (rect.x_mm, rect.y_mm + rect.h_mm * 0.55, 1.4);
                for k in 0..4 {
                    let seg = bar_mm / 4.0;
                    if k % 2 == 0 {
                        cr.set_source_rgba(ink[0], ink[1], ink[2], 1.0);
                    } else {
                        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
                    }
                    cr.rectangle(x0 + seg * k as f64, y0, seg, bh);
                    cr.fill()?;
                }
                cr.set_source_rgba(ink[0], ink[1], ink[2], 1.0);
                cr.set_line_width(0.2);
                cr.rectangle(x0, y0, bar_mm, bh);
                cr.stroke()?;
                cr.set_font_size(text_size_mm(*size_pt));
                let label = format!("{} {label_unit}", trim_num(len / div));
                cr.move_to(x0, y0 - 0.8);
                cr.show_text("0")?;
                let w = cr.text_extents(&label)?.x_advance();
                cr.move_to(x0 + bar_mm - w / 2.0, y0 - 0.8);
                cr.show_text(&label)?;
                rep.scale_bar = Some(format!("{label} = {bar_mm:.2} mm"));
            }
            Element::Annotation { rect, text, size_pt, target } => {
                if let Some(t) = target {
                    let (tx, ty) = scene.to_page(t[0], t[1]);
                    cr.set_source_rgba(ink[0], ink[1], ink[2], 1.0);
                    cr.set_line_width(0.3);
                    cr.move_to(rect.x_mm + rect.w_mm / 2.0, rect.y_mm + rect.h_mm);
                    cr.line_to(tx, ty);
                    cr.stroke()?;
                    cr.arc(tx, ty, 0.8, 0.0, std::f64::consts::TAU);
                    cr.fill()?;
                }
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
                cr.rectangle(rect.x_mm, rect.y_mm, rect.w_mm, rect.h_mm);
                cr.fill()?;
                cr.set_source_rgba(ink[0], ink[1], ink[2], 1.0);
                cr.set_line_width(0.2);
                cr.rectangle(rect.x_mm, rect.y_mm, rect.w_mm, rect.h_mm);
                cr.stroke()?;
                cr.set_font_size(text_size_mm(*size_pt));
                let mut y = rect.y_mm + 1.0 + text_size_mm(*size_pt);
                for line in wrap(cr, text, rect.w_mm - 2.0)? {
                    cr.move_to(rect.x_mm + 1.0, y);
                    cr.show_text(&line)?;
                    y += text_size_mm(*size_pt) * 1.25;
                }
            }
        }
    }
    Ok(())
}

fn trim_num(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Greedy word wrap to a width (mm) at the current font size.
fn wrap(cr: &Context, text: &str, width: f64) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let cand = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if !line.is_empty() && cr.text_extents(&cand)?.x_advance() > width {
                out.push(std::mem::take(&mut line));
                line = word.to_string();
            } else {
                line = cand;
            }
        }
        out.push(line);
    }
    Ok(out)
}

/// Draw the whole page (or only the frame contents when `frame_only`) in page-mm units.
pub fn draw(cr: &Context, scene: &MapScene, fonts: &Fonts, frame_only: bool) -> Result<RenderReport> {
    draw_with_images(cr, scene, fonts, &Images::load(scene, true)?, frame_only)
}

fn draw_with_images(
    cr: &Context,
    scene: &MapScene,
    fonts: &Fonts,
    images: &Images,
    frame_only: bool,
) -> Result<RenderReport> {
    set_font_options(cr)?;
    let mut rep = RenderReport::default();
    draw_background(cr, scene, frame_only)?;
    cr.save()?;
    clip_frame(cr, scene.frame);
    draw_layers(cr, scene, images, &mut rep)?;
    (rep.labels_placed, rep.labels_skipped) = draw_labels(cr, scene, fonts)?;
    cr.restore()?;
    if !frame_only {
        draw_page_elements(cr, scene, fonts, &mut rep)?;
    }
    Ok(rep)
}

fn set_font_options(cr: &Context) -> Result<()> {
    // Unhinted metrics: text advances (and so label collisions, wrapping and the report) do not
    // depend on the output resolution, so a preview places exactly the labels an export does.
    let mut fo = cairo::FontOptions::new()?;
    fo.set_hint_metrics(cairo::HintMetrics::Off);
    fo.set_hint_style(cairo::HintStyle::None);
    cr.set_font_options(&fo);
    Ok(())
}

fn draw_background(cr: &Context, scene: &MapScene, frame_only: bool) -> Result<()> {
    if let Some(bg) = scene.page.background {
        cr.set_source_rgba(bg[0], bg[1], bg[2], bg[3]);
        if frame_only {
            cr.rectangle(scene.frame.x_mm, scene.frame.y_mm, scene.frame.w_mm, scene.frame.h_mm);
        } else {
            cr.rectangle(0.0, 0.0, scene.page.width_mm, scene.page.height_mm);
        }
        cr.fill()?;
    }
    Ok(())
}

fn clip_frame(cr: &Context, f: Rect) {
    cr.rectangle(f.x_mm, f.y_mm, f.w_mm, f.h_mm);
    cr.clip();
}

fn draw_page_elements(
    cr: &Context,
    scene: &MapScene,
    fonts: &Fonts,
    report: &mut RenderReport,
) -> Result<()> {
    let f = scene.frame;
    cr.set_source_rgba(0.1, 0.1, 0.1, 1.0);
    cr.set_line_width(0.3);
    cr.rectangle(f.x_mm, f.y_mm, f.w_mm, f.h_mm);
    cr.stroke()?;
    draw_elements(cr, scene, fonts, report)
}

/// Cairo keeps its own recording of the page. An owned scene can be freed before finalization.
pub fn render_pdf(scene: impl Borrow<MapScene>, out: &std::path::Path) -> Result<RenderReport> {
    let fonts = Fonts::load()?;
    let map = scene.borrow();
    let surf = cairo::PdfSurface::new(map.page.width_mm * PT_PER_MM, map.page.height_mm * PT_PER_MM, out)?;
    surf.set_metadata(cairo::PdfMetadata::Title, &map.title)?;
    surf.set_metadata(cairo::PdfMetadata::Subject, &format!("solvor-scene:{}", map.digest))?;
    surf.set_metadata(cairo::PdfMetadata::Creator, "Solvor GIS")?;
    // A fixed date keeps identical scenes byte-identical.
    surf.set_metadata(cairo::PdfMetadata::CreateDate, "2000-01-01T00:00:00Z")?;
    let cr = Context::new(&surf)?;
    cr.scale(PT_PER_MM, PT_PER_MM);
    let rep = draw_with_images(&cr, map, &fonts, &Images::load(map, false)?, false)?;
    drop(cr);
    drop(scene);
    surf.finish();
    Ok(rep)
}

pub fn render_svg(scene: &MapScene, out: &std::path::Path) -> Result<RenderReport> {
    use crate::svg::{self, PATHS_PER_PART};

    let fonts = Fonts::load()?;
    let width = scene.page.width_mm * PT_PER_MM;
    let height = scene.page.height_mm * PT_PER_MM;
    let shapes = scene
        .layers
        .iter()
        .map(|layer| match layer {
            SceneLayer::Shapes { shapes, .. } => shapes.len(),
            SceneLayer::Image { .. } => 0,
        })
        .sum::<usize>();
    if shapes > PATHS_PER_PART {
        return render_svg_parts(scene, &fonts, svg::Document::new(width, height, out)?);
    }
    // The surface is sized in points, so the document unit must be points too (the numbers are
    // not converted: labelling them "mm" would print the page 2.83 times too large).
    let surf = svg::surface(width, height, out)?;
    let cr = Context::new(&surf)?;
    cr.scale(PT_PER_MM, PT_PER_MM);
    let rep = draw(&cr, scene, &fonts, false)?;
    drop(cr);
    svg::finish(surf)?;
    Ok(rep)
}

fn render_svg_parts(
    scene: &MapScene,
    fonts: &Fonts,
    mut document: crate::svg::Document,
) -> Result<RenderReport> {
    use crate::svg::{PATHS_PER_PART, Pen};

    let mut report = RenderReport::default();
    let project = scene.page_projection();
    let mut pen: Option<Pen> = None;
    document.part(|cr| draw_background(cr, scene, false))?;
    for layer in &scene.layers {
        match layer {
            SceneLayer::Image { png, bounds, opacity, .. } => {
                let image = load_image(png)?;
                document.part(|cr| {
                    clip_frame(cr, scene.frame);
                    draw_image(cr, scene, &image, *bounds, *opacity)
                })?;
                report.images += 1;
            }
            SceneLayer::Shapes { shapes, opacity, .. } => {
                for paths in shapes.chunks(PATHS_PER_PART) {
                    pen = Some(document.part(|cr| {
                        clip_frame(cr, scene.frame);
                        if let Some(pen) = &pen {
                            pen.apply(cr);
                        }
                        draw_shapes(cr, paths, *opacity, &project)?;
                        Ok(Pen::save(cr))
                    })?);
                    report.shapes += paths.len();
                }
            }
        }
    }
    document.part(|cr| {
        set_font_options(cr)?;
        cr.save()?;
        clip_frame(cr, scene.frame);
        if let Some(pen) = &pen {
            pen.apply(cr);
        }
        (report.labels_placed, report.labels_skipped) = draw_labels(cr, scene, fonts)?;
        cr.restore()?;
        draw_page_elements(cr, scene, fonts, &mut report)
    })?;
    document.finish()?;
    Ok(report)
}

/// Output size in pixels of the page (or the frame) at a DPI, checked against the limits.
pub fn pixel_size(w_mm: f64, h_mm: f64, dpi: f64) -> Result<(u32, u32)> {
    if !(10.0..=1200.0).contains(&dpi) {
        bail!("resolution must be between 10 and 1200 dpi ({dpi} given)");
    }
    let px = dpi / MM_PER_INCH;
    let (w, h) = ((w_mm * px).round() as u32, (h_mm * px).round() as u32);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || (w as f64 * h as f64) / 1e6 > MAX_MEGAPIXELS {
        bail!(
            "{w} × {h} px at {dpi} dpi is over the limit ({MAX_SIDE} px per side, {MAX_MEGAPIXELS} megapixels); choose a lower resolution"
        );
    }
    Ok((w, h))
}

/// Render rows of RGBA (straight alpha) in bands; `frame_only` renders the frame alone.
pub fn render_rows(
    scene: &MapScene,
    dpi: f64,
    frame_only: bool,
    band_rows: u32,
    mut sink: impl FnMut(u32, u32, &[u8]) -> Result<()>,
) -> Result<(u32, u32, RenderReport)> {
    render_rows_mut(scene, dpi, frame_only, band_rows, |y, rows, data| sink(y, rows, data))
}

fn render_rows_mut(
    scene: &MapScene,
    dpi: f64,
    frame_only: bool,
    band_rows: u32,
    mut sink: impl FnMut(u32, u32, &mut [u8]) -> Result<()>,
) -> Result<(u32, u32, RenderReport)> {
    let fonts = Fonts::load()?;
    let (ox, oy, w_mm, h_mm) = if frame_only {
        (scene.frame.x_mm, scene.frame.y_mm, scene.frame.w_mm, scene.frame.h_mm)
    } else {
        (0.0, 0.0, scene.page.width_mm, scene.page.height_mm)
    };
    let (width, height) = pixel_size(w_mm, h_mm, dpi)?;
    // Each axis maps the page (or frame) onto whole pixels, so the edges are fully covered and a
    // georeferenced frame's pixels match its transform exactly (the axes differ by < 0.05 %).
    let (sx, sy) = (width as f64 / w_mm, height as f64 / h_mm);
    let images = Images::load(scene, false)?;
    let mut band = ImageSurface::create(Format::ARgb32, width as i32, band_rows as i32)?;
    let row_bytes = width as usize * 4;
    let mut y0 = 0u32;
    let mut report = RenderReport::default();
    while y0 < height {
        let rows = band_rows.min(height - y0);
        {
            let cr = Context::new(&band)?;
            cr.set_operator(cairo::Operator::Clear);
            cr.paint()?;
            cr.set_operator(cairo::Operator::Over);
            cr.translate(0.0, -(y0 as f64));
            cr.scale(sx, sy);
            cr.translate(-ox, -oy);
            report = draw_with_images(&cr, scene, &fonts, &images, frame_only)?;
        }
        band.flush();
        let stride = band.stride() as usize;
        let mut data = band.data()?;
        // Reuse the surface's storage for the encoder. The next drawing pass clears the
        // entire surface before Cairo reads its pixels again.
        for row in data[..rows as usize * stride].chunks_exact_mut(stride) {
            for pixel in row[..row_bytes].as_chunks_mut::<4>().0 {
                // Cairo ARGB32 is premultiplied native-endian 0xAARRGGBB.
                let v = u32::from_ne_bytes(*pixel);
                let a = (v >> 24) as u8;
                *pixel = match a {
                    0 => [0; 4],
                    255 => [(v >> 16) as u8, (v >> 8) as u8, v as u8, a],
                    _ => {
                        let un = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                        [un((v >> 16) as u8), un((v >> 8) as u8), un(v as u8), a]
                    }
                };
            }
        }
        if stride != row_bytes {
            for row in 1..rows as usize {
                let start = row * stride;
                data.copy_within(start..start + row_bytes, row * row_bytes);
            }
        }
        sink(y0, rows, &mut data[..rows as usize * row_bytes])?;
        y0 += rows;
    }
    Ok((width, height, report))
}

/// PNG (RGBA, alpha kept where the page is transparent) or JPEG (RGB on `background`).
pub fn render_image(
    scene: &MapScene,
    dpi: f64,
    jpeg_quality: Option<u8>,
    out: &std::path::Path,
) -> Result<(u32, u32, RenderReport)> {
    let file = std::io::BufWriter::new(std::fs::File::create(out)?);
    let (width, height) = pixel_size(scene.page.width_mm, scene.page.height_mm, dpi)?;
    enum Sink {
        Png(png::StreamWriter<'static, std::io::BufWriter<std::fs::File>>),
        Jpeg(mozjpeg::compress::CompressStarted<std::io::BufWriter<std::fs::File>>),
    }
    let mut sink = match jpeg_quality {
        None => {
            let mut enc = png::Encoder::new(file, width, height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let ppm = (dpi / 0.0254).round() as u32;
            enc.set_pixel_dims(Some(png::PixelDimensions { xppu: ppm, yppu: ppm, unit: png::Unit::Meter }));
            enc.add_text_chunk("Software".into(), "Solvor GIS".into())?;
            enc.add_text_chunk("Comment".into(), format!("solvor-scene:{}", scene.digest))?;
            Sink::Png(enc.write_header()?.into_stream_writer()?)
        }
        Some(q) => {
            let mut c = mozjpeg::Compress::new(mozjpeg::ColorSpace::JCS_RGB);
            c.set_size(width as usize, height as usize);
            c.set_fastest_defaults();
            c.set_optimize_scans(false);
            c.set_optimize_coding(false);
            c.set_quality(q as f32);
            c.set_pixel_density(mozjpeg::PixelDensity {
                unit: mozjpeg::PixelDensityUnit::Inches,
                x: dpi.round() as u16,
                y: dpi.round() as u16,
            });
            Sink::Jpeg(c.start_compress(file)?)
        }
    };
    let bg = scene.page.background.unwrap_or([1.0, 1.0, 1.0, 1.0]);
    let (_, _, rep) = render_rows_mut(scene, dpi, false, 256, |_, _, rgba| {
        match &mut sink {
            Sink::Png(w) => w.write_all(rgba)?,
            Sink::Jpeg(c) => {
                // JPEG has no alpha. Composite each pixel and pack it into the same
                // band, reading its four source bytes before writing the three output bytes.
                let pixels = rgba.len() / 4;
                for i in 0..pixels {
                    let [r, g, b, alpha] = *rgba[i * 4..].first_chunk::<4>().expect("RGBA pixel");
                    let a = alpha as f64 / 255.0;
                    let px = [r, g, b];
                    for k in 0..3 {
                        rgba[i * 3 + k] = (px[k] as f64 * a + bg[k] * 255.0 * (1.0 - a)).round() as u8;
                    }
                }
                c.write_scanlines(&rgba[..pixels * 3])?;
            }
        }
        Ok(())
    })?;
    match sink {
        Sink::Png(w) => w.finish()?,
        Sink::Jpeg(c) => {
            let mut f = c.finish()?;
            f.flush()?;
        }
    }
    Ok((width, height, rep))
}
