//! Serializable print scene and its Cairo renderer.
//!
//! The same scene renders to PDF and SVG (vector paths, embedded font subsets via a
//! pinned FreeType face) and to PNG/JPEG in bounded horizontal bands so memory does
//! not grow with output size. [`map`] holds the map scene model used by print layouts.

pub mod map;
pub mod memory;
mod paths;
mod svg;

use std::{io::Write, path::Path};

use anyhow::{Context as _, Result, bail};
use cairo::{Context, Format, ImageSurface};
use serde::{Deserialize, Serialize};

use paths::{PathCollection, PathView, Paths, iter_paths};

pub const MM_PER_INCH: f64 = 25.4;
pub const PT_PER_MM: f64 = 72.0 / MM_PER_INCH;

#[derive(Debug, Clone, Deserialize)]
pub struct SceneData<P> {
    pub page: Page,
    pub map_frame: Rect,
    pub extent: Extent,
    #[serde(default)]
    pub raster: Option<RasterLayer>,
    #[serde(default)]
    pub paths: P,
    #[serde(default)]
    pub labels: Vec<Label>,
    pub title: TextItem,
    pub attribution: TextItem,
    pub north_arrow: NorthArrow,
}

pub type Scene = SceneData<Vec<PathItem>>;
/// The same scene format with its paths stored compactly as they are read.
pub type PackedScene = SceneData<Paths>;

#[derive(Debug, Clone, Deserialize)]
pub struct Page {
    pub width_mm: f64,
    pub height_mm: f64,
    pub background: [f64; 3],
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Rect {
    pub x_mm: f64,
    pub y_mm: f64,
    pub w_mm: f64,
    pub h_mm: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Extent {
    pub crs: String,
    pub minx: f64,
    pub miny: f64,
    pub maxx: f64,
    pub maxy: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RasterLayer {
    /// RGBA PNG path relative to the scene file.
    pub png: String,
    /// [minx, miny, maxx, maxy] in the extent CRS.
    pub bounds: [f64; 4],
}

#[derive(Debug, Clone, Deserialize)]
pub struct PathItem {
    pub coords: Vec<[f64; 2]>,
    pub stroke: Option<[f64; 3]>,
    pub fill: Option<[f64; 4]>,
    #[serde(default = "default_width")]
    pub width_mm: f64,
    #[serde(default)]
    pub closed: bool,
}

fn default_width() -> f64 {
    0.3
}

#[derive(Debug, Clone, Deserialize)]
pub struct Label {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub size_pt: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TextItem {
    pub text: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub size_pt: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NorthArrow {
    pub x_mm: f64,
    pub y_mm: f64,
    pub size_mm: f64,
    #[serde(default)]
    pub bearing_deg: f64,
}

/// Loaded resources shared by every render of a scene.
pub struct Resources {
    pub font: cairo::FontFace,
    _ft_face: freetype::face::Face,
    pub raster: Option<ImageSurface>,
}

impl Resources {
    pub fn load(scene: &Scene, scene_dir: &Path, font_path: &Path) -> Result<Self> {
        Self::load_with_png(scene, scene_dir, font_path, true)
    }

    fn load_with_png<P>(
        scene: &SceneData<P>,
        scene_dir: &Path,
        font_path: &Path,
        keep_png: bool,
    ) -> Result<Self> {
        let lib = freetype::Library::init().context("init FreeType")?;
        let face =
            lib.new_face(font_path, 0).with_context(|| format!("load font {}", font_path.display()))?;
        let font = cairo::FontFace::create_from_ft(&face).context("cairo FT font face")?;
        let raster = match &scene.raster {
            Some(r) => {
                let mut f = std::fs::File::open(scene_dir.join(&r.png))
                    .with_context(|| format!("open raster {}", r.png))?;
                let image = ImageSurface::create_from_png(&mut f).context("decode raster PNG")?;
                if !keep_png {
                    discard_png_bytes(&image)?;
                }
                Some(image)
            }
            None => None,
        };
        Ok(Self { font, _ft_face: face, raster })
    }
}

impl PackedScene {
    pub fn load_resources(&self, scene_dir: &Path, font_path: &Path, keep_png: bool) -> Result<Resources> {
        Resources::load_with_png(self, scene_dir, font_path, keep_png)
    }

    pub fn render_vector_pair(self, res: Resources, pdf: &Path, svg: &Path) -> Result<()> {
        render_vector_pair_impl(self, res, pdf, svg)
    }

    pub fn render_raster(
        &self,
        res: &Resources,
        dpi: f64,
        band_rows: u32,
        fmt: RasterFormat,
        out: &Path,
    ) -> Result<RasterStats> {
        render_raster_impl(self, res, dpi, band_rows, fmt, out)
    }
}

/// Draw the scene in page millimetre units onto `cr` (caller sets the device scale).
pub fn draw(cr: &Context, scene: &Scene, res: &Resources) -> Result<()> {
    draw_visible(cr, scene, res, |_| true)
}

fn draw_visible(
    cr: &Context,
    scene: &SceneData<impl PathCollection>,
    res: &Resources,
    is_visible: impl Fn(usize) -> bool,
) -> Result<()> {
    draw_part(
        cr,
        scene,
        res,
        SceneSection::WHOLE,
        iter_paths(&scene.paths, 0..scene.paths.len()),
        &mut None,
        is_visible,
    )
}

struct SceneSection {
    first: bool,
    last: bool,
}

impl SceneSection {
    const WHOLE: Self = Self { first: true, last: true };
}

fn draw_part<'a>(
    cr: &Context,
    scene: &SceneData<impl PathCollection>,
    res: &Resources,
    section: SceneSection,
    paths: impl Iterator<Item = PathView<'a>>,
    pen: &mut Option<svg::Pen>,
    is_visible: impl Fn(usize) -> bool,
) -> Result<()> {
    if section.first {
        let [r, g, b] = scene.page.background;
        cr.set_source_rgb(r, g, b);
        cr.rectangle(0.0, 0.0, scene.page.width_mm, scene.page.height_mm);
        cr.fill()?;
    }

    let f = scene.map_frame;
    let e = &scene.extent;
    let sx = f.w_mm / (e.maxx - e.minx);
    let sy = f.h_mm / (e.maxy - e.miny);
    let s = sx.min(sy);
    let to_page = |x: f64, y: f64| (f.x_mm + (x - e.minx) * s, f.y_mm + (e.maxy - y) * s);

    // Map frame clip: raster and vectors never draw outside it.
    cr.save()?;
    cr.rectangle(f.x_mm, f.y_mm, f.w_mm, f.h_mm);
    cr.clip();
    if let Some(pen) = pen.as_ref() {
        pen.apply(cr);
    }
    if section.first
        && let (Some(layer), Some(img)) = (&scene.raster, &res.raster)
    {
        let [minx, miny, maxx, maxy] = layer.bounds;
        let (px, py) = to_page(minx, maxy);
        let w_mm = (maxx - minx) * s;
        let h_mm = (maxy - miny) * s;
        cr.save()?;
        cr.translate(px, py);
        cr.scale(w_mm / img.width() as f64, h_mm / img.height() as f64);
        cr.set_source_surface(img, 0.0, 0.0)?;
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint()?;
        cr.restore()?;
    }
    for (index, PathView { coordinates, paint }) in paths.enumerate() {
        if coordinates.len() < 2 {
            continue;
        }
        cr.new_path();
        if !is_visible(index) {
            continue;
        }
        let (x0, y0) = to_page(coordinates[0][0], coordinates[0][1]);
        cr.move_to(x0, y0);
        for c in &coordinates[1..] {
            let (x, y) = to_page(c[0], c[1]);
            cr.line_to(x, y);
        }
        if paint.closed {
            cr.close_path();
        }
        if let Some([r, g, b, a]) = paint.fill {
            cr.set_source_rgba(r, g, b, a);
            if paint.stroke.is_some() {
                cr.fill_preserve()?;
            } else {
                cr.fill()?;
            }
        }
        if let Some([r, g, b]) = paint.stroke {
            cr.set_source_rgb(r, g, b);
            cr.set_line_width(paint.width_mm);
            cr.set_line_join(cairo::LineJoin::Round);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.stroke()?;
        }
    }
    if !section.last {
        *pen = Some(svg::Pen::save(cr));
        cr.restore()?;
        return Ok(());
    }
    cr.set_font_face(&res.font);
    for l in &scene.labels {
        let (x, y) = to_page(l.x, l.y);
        cr.set_font_size(l.size_pt / PT_PER_MM);
        halo_text(cr, &l.text, x, y)?;
    }
    cr.restore()?;

    // Frame outline
    cr.set_source_rgb(0.1, 0.1, 0.1);
    cr.set_line_width(0.35);
    cr.rectangle(f.x_mm, f.y_mm, f.w_mm, f.h_mm);
    cr.stroke()?;

    cr.set_font_face(&res.font);
    for t in [&scene.title, &scene.attribution] {
        cr.set_source_rgb(0.05, 0.05, 0.05);
        cr.set_font_size(t.size_pt / PT_PER_MM);
        cr.move_to(t.x_mm, t.y_mm);
        cr.show_text(&t.text)?;
    }
    north_arrow(cr, &scene.north_arrow, &res.font)?;
    Ok(())
}

fn halo_text(cr: &Context, text: &str, x: f64, y: f64) -> Result<()> {
    cr.move_to(x, y);
    cr.text_path(text);
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.set_line_width(0.6);
    cr.stroke()?;
    cr.move_to(x, y);
    cr.set_source_rgb(0.1, 0.1, 0.1);
    cr.show_text(text)?;
    Ok(())
}

fn north_arrow(cr: &Context, n: &NorthArrow, font: &cairo::FontFace) -> Result<()> {
    cr.save()?;
    cr.translate(n.x_mm, n.y_mm);
    cr.rotate(-n.bearing_deg.to_radians());
    let h = n.size_mm;
    cr.move_to(0.0, -h / 2.0);
    cr.line_to(h * 0.25, h / 2.0);
    cr.line_to(0.0, h * 0.3);
    cr.close_path();
    cr.set_source_rgb(0.1, 0.1, 0.1);
    cr.fill()?;
    cr.move_to(0.0, -h / 2.0);
    cr.line_to(-h * 0.25, h / 2.0);
    cr.line_to(0.0, h * 0.3);
    cr.close_path();
    cr.set_line_width(0.3);
    cr.stroke()?;
    cr.set_font_face(font);
    cr.set_font_size(h * 0.35);
    let ext = cr.text_extents("N")?;
    cr.move_to(-ext.width() / 2.0 - ext.x_bearing(), -h / 2.0 - 1.0);
    cr.show_text("N")?;
    cr.restore()?;
    Ok(())
}

fn draw_pdf(
    scene: &SceneData<impl PathCollection>,
    out: &Path,
    draw: impl FnOnce(&Context) -> Result<()>,
) -> Result<cairo::PdfSurface> {
    let surf =
        cairo::PdfSurface::new(scene.page.width_mm * PT_PER_MM, scene.page.height_mm * PT_PER_MM, out)?;
    surf.set_metadata(cairo::PdfMetadata::Creator, "Solvor GIS print-export proof")?;
    let cr = Context::new(&surf)?;
    cr.scale(PT_PER_MM, PT_PER_MM);
    draw(&cr)?;
    Ok(surf)
}

pub fn render_pdf(scene: &Scene, res: &Resources, out: &Path) -> Result<()> {
    let surf = draw_pdf(scene, out, |cr| draw(cr, scene, res))?;
    surf.finish();
    Ok(())
}

/// Render both vector formats with one raster decode.
pub fn render_vector_pair(scene: Scene, res: Resources, pdf: &Path, svg: &Path) -> Result<()> {
    render_vector_pair_impl(scene, res, pdf, svg)
}

fn render_vector_pair_impl(
    scene: SceneData<impl PathCollection>,
    res: Resources,
    pdf: &Path,
    svg: &Path,
) -> Result<()> {
    render_svg_impl(&scene, &res, svg)?;
    if let Some(image) = &res.raster {
        discard_png_bytes(image)?;
    }
    let surf = draw_pdf(&scene, pdf, |cr| draw_visible(cr, &scene, &res, |_| true))?;
    drop(scene);
    drop(res);
    surf.finish();
    Ok(())
}

fn discard_png_bytes(image: &ImageSurface) -> Result<()> {
    // Cairo's PNG decoder attaches the original file for SVG embedding. PDF and raster
    // surfaces read the decoded pixels and can release the compressed copy.
    image.set_mime_data(cairo::MIME_TYPE_PNG, [])?;
    Ok(())
}

pub fn render_svg(scene: &Scene, res: &Resources, out: &Path) -> Result<()> {
    render_svg_impl(scene, res, out)
}

fn render_svg_impl(scene: &SceneData<impl PathCollection>, res: &Resources, out: &Path) -> Result<()> {
    let width = scene.page.width_mm * PT_PER_MM;
    let height = scene.page.height_mm * PT_PER_MM;
    if scene.paths.len() > svg::PATHS_PER_PART {
        let mut document = svg::Document::new(width, height, out)?;
        let mut pen = None;
        for start in (0..scene.paths.len()).step_by(svg::PATHS_PER_PART) {
            let end = (start + svg::PATHS_PER_PART).min(scene.paths.len());
            let section = SceneSection { first: start == 0, last: end == scene.paths.len() };
            let paths = iter_paths(&scene.paths, start..end);
            document.part(|cr| draw_part(cr, scene, res, section, paths, &mut pen, |_| true))?;
        }
        return document.finish();
    }
    let surf = svg::surface(width, height, out)?;
    let cr = Context::new(&surf)?;
    cr.scale(PT_PER_MM, PT_PER_MM);
    draw_visible(&cr, scene, res, |_| true)?;
    drop(cr);
    svg::finish(surf)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterFormat {
    Png,
    Jpeg { quality: u8 },
}

#[derive(Debug, serde::Serialize)]
pub struct RasterStats {
    pub width: u32,
    pub height: u32,
    pub band_rows: u32,
    pub bands: u32,
    pub bytes_written: u64,
    pub seconds: f64,
    pub band_buffer_bytes: u64,
}

/// Render `scene` at `dpi` to PNG/JPEG, `band_rows` output rows at a time.
pub fn render_raster(
    scene: &Scene,
    res: &Resources,
    dpi: f64,
    band_rows: u32,
    fmt: RasterFormat,
    out: &Path,
) -> Result<RasterStats> {
    render_raster_impl(scene, res, dpi, band_rows, fmt, out)
}

fn render_raster_impl(
    scene: &SceneData<impl PathCollection>,
    res: &Resources,
    dpi: f64,
    band_rows: u32,
    fmt: RasterFormat,
    out: &Path,
) -> Result<RasterStats> {
    let t0 = std::time::Instant::now();
    let px_per_mm = dpi / MM_PER_INCH;
    let width = (scene.page.width_mm * px_per_mm).round() as u32;
    let height = (scene.page.height_mm * px_per_mm).round() as u32;
    if width == 0 || height == 0 || width > 65_000 || height > 65_000 {
        bail!("output size {width}x{height} outside supported range");
    }
    let file = std::io::BufWriter::new(std::fs::File::create(out)?);
    let mut sink = match fmt {
        RasterFormat::Png => {
            let mut enc = png::Encoder::new(file, width, height);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_pixel_dims(Some(png::PixelDimensions {
                xppu: (dpi / 0.0254).round() as u32,
                yppu: (dpi / 0.0254).round() as u32,
                unit: png::Unit::Meter,
            }));
            Sink::Png(enc.write_header()?.into_stream_writer()?)
        }
        RasterFormat::Jpeg { quality } => {
            // Cairo RGB24 is native-endian 0x00RRGGBB. libjpeg can read the padding directly.
            let color_space = if cfg!(target_endian = "little") {
                mozjpeg::ColorSpace::JCS_EXT_BGRX
            } else {
                mozjpeg::ColorSpace::JCS_EXT_XRGB
            };
            let mut c = mozjpeg::Compress::new(color_space);
            c.set_size(width as usize, height as usize);
            // Baseline sequential Huffman-default JPEG: mozjpeg's default profile (progressive
            // scans, optimized coding, trellis) buffers whole-image coefficients, which defeats
            // banded rendering. These settings stream scanlines in bounded memory.
            c.set_fastest_defaults();
            c.set_optimize_scans(false);
            c.set_optimize_coding(false);
            c.set_quality(quality as f32);
            c.set_pixel_density(mozjpeg::PixelDensity {
                unit: mozjpeg::PixelDensityUnit::Inches,
                x: dpi.round() as u16,
                y: dpi.round() as u16,
            });
            Sink::Jpeg(c.start_compress(file)?)
        }
    };
    let mut band = ImageSurface::create(Format::Rgb24, width as i32, band_rows as i32)?;
    let band_buffer_bytes = (band.stride() as u64) * band_rows as u64;
    let mut row_rgb = vec![0u8; width as usize * 3];
    let bounds = raster_path_bounds(scene, px_per_mm);
    let mut y0 = 0u32;
    let mut bands = 0;
    while y0 < height {
        let rows = band_rows.min(height - y0);
        {
            let cr = Context::new(&band)?;
            cr.translate(0.0, -(y0 as f64));
            cr.scale(px_per_mm, px_per_mm);
            draw_visible(&cr, scene, res, |i| {
                let [top, bottom] = bounds[i];
                top <= (y0 + rows) as f64 && bottom >= y0 as f64
            })?;
        }
        band.flush();
        let stride = band.stride() as usize;
        let data = band.data()?;
        let data = &data[..rows as usize * stride];
        match &mut sink {
            Sink::Jpeg(c) => c.write_scanlines(data)?,
            Sink::Png(w) => {
                for line in data.chunks_exact(stride) {
                    let pixels = &line[..width as usize * 4];
                    for (src, dst) in pixels.as_chunks::<4>().0.iter().zip(row_rgb.as_chunks_mut::<3>().0) {
                        let v = u32::from_ne_bytes(*src);
                        *dst = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
                    }
                    w.write_all(&row_rgb)?;
                }
            }
        }
        y0 += rows;
        bands += 1;
    }
    sink.finish()?;
    Ok(RasterStats {
        width,
        height,
        band_rows,
        bands,
        bytes_written: std::fs::metadata(out)?.len(),
        seconds: t0.elapsed().as_secs_f64(),
        band_buffer_bytes,
    })
}

fn raster_path_bounds(scene: &SceneData<impl PathCollection>, px_per_mm: f64) -> Vec<[f64; 2]> {
    const UNBOUNDED: [f64; 2] = [f64::NEG_INFINITY, f64::INFINITY];
    let f = scene.map_frame;
    let e = &scene.extent;
    let scale = (f.w_mm / (e.maxx - e.minx)).min(f.h_mm / (e.maxy - e.miny));
    iter_paths(&scene.paths, 0..scene.paths.len())
        .map(|PathView { coordinates, paint }| {
            if paint.stroke.is_none() && paint.fill.is_none() {
                return UNBOUNDED;
            }
            let padding = paint.width_mm.abs() * px_per_mm / 2.0 + 2.0;
            let mut top = f64::INFINITY;
            let mut bottom = f64::NEG_INFINITY;
            for [x, y] in coordinates {
                let screen_x = (f.x_mm + (x - e.minx) * scale) * px_per_mm;
                let screen_y = (f.y_mm + (e.maxy - y) * scale) * px_per_mm;
                // Leave unusually large coordinates to Cairo's own clipping and error handling.
                if !(-1e6..=1e6).contains(&screen_x) || !(-1e6..=1e6).contains(&screen_y) {
                    return UNBOUNDED;
                }
                top = top.min(screen_y);
                bottom = bottom.max(screen_y);
            }
            if padding.is_finite() { [top - padding, bottom + padding] } else { UNBOUNDED }
        })
        .collect()
}

enum Sink {
    Png(png::StreamWriter<'static, std::io::BufWriter<std::fs::File>>),
    Jpeg(mozjpeg::compress::CompressStarted<std::io::BufWriter<std::fs::File>>),
}

impl Sink {
    fn finish(self) -> Result<()> {
        match self {
            Sink::Png(w) => w.finish()?,
            Sink::Jpeg(c) => {
                let mut f = c.finish()?;
                f.flush()?;
            }
        }
        Ok(())
    }
}
