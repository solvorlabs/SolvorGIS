//! Cartography: renderer rules for print, field summaries and chart aggregates, print
//! scenes and the export runner (decision 0022).

pub mod print;
pub mod source;
pub mod stats;
pub mod style;

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    DriverManager, Metadata,
    raster::{Buffer, RasterCreationOptions},
    spatial_ref::SpatialRef,
};
use memchr::memmem;
use serde::{Deserialize, Serialize};
use solvor_print_export::map::{self, MapScene, RenderReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Pdf,
    Svg,
    Png,
    Jpeg,
    /// Georeferenced GeoTIFF of the map frame (EPSG:3857, RGBA, no page decorations).
    Geotiff,
}

impl ExportFormat {
    pub fn ext(self) -> &'static str {
        match self {
            ExportFormat::Pdf => "pdf",
            ExportFormat::Svg => "svg",
            ExportFormat::Png => "png",
            ExportFormat::Jpeg => "jpg",
            ExportFormat::Geotiff => "tif",
        }
    }
    pub fn mime(self) -> &'static str {
        match self {
            ExportFormat::Pdf => "application/pdf",
            ExportFormat::Svg => "image/svg+xml",
            ExportFormat::Png => "image/png",
            ExportFormat::Jpeg => "image/jpeg",
            ExportFormat::Geotiff => "image/tiff",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub format: ExportFormat,
    #[serde(default)]
    pub dpi: Option<f64>,
    /// JPEG quality 1–100 (default 90).
    #[serde(default)]
    pub quality: Option<u8>,
    /// PNG/GeoTIFF: transparent page/frame background instead of the page colour.
    #[serde(default)]
    pub transparent: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub path: PathBuf,
    pub file_name: String,
    pub format: ExportFormat,
    pub bytes: u64,
    pub mime: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dpi: Option<f64>,
    pub page_mm: [f64; 2],
    pub scene_digest: String,
    pub report: RenderReport,
    pub info: print::SceneInfo,
    /// What the validation step read back from the staged file.
    pub validated: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geotransform: Option<[f64; 6]>,
}

fn safe_name(s: &str) -> String {
    let n: String =
        s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    // One dash for each run of separators ("Delft – A4" → "Delft-A4").
    let mut collapsed = String::with_capacity(n.len());
    for c in n.chars() {
        if c != '-' || !collapsed.ends_with('-') {
            collapsed.push(c);
        }
    }
    let n = collapsed.trim_matches('-').to_string();
    if n.is_empty() { "map".into() } else { n.chars().take(80).collect() }
}

/// Render a scene to a staged file, validate it, then move it to `out_dir/<name>.<ext>`.
pub fn export_scene(
    scene: &MapScene,
    info: print::SceneInfo,
    req: &ExportRequest,
    out_dir: &Path,
    name: &str,
) -> Result<ExportResult> {
    export_resolved_scene(Cow::Borrowed(scene), info, req, out_dir, name)
}

fn export_resolved_scene(
    mut scene: Cow<'_, MapScene>,
    info: print::SceneInfo,
    req: &ExportRequest,
    out_dir: &Path,
    name: &str,
) -> Result<ExportResult> {
    std::fs::create_dir_all(out_dir)?;
    // Never overwrite an earlier export: "map.pdf", then "map-2.pdf", "map-3.pdf"…
    let stem = safe_name(name);
    let file_name = (1..10_000)
        .map(|i| {
            if i == 1 {
                format!("{stem}.{}", req.format.ext())
            } else {
                format!("{stem}-{i}.{}", req.format.ext())
            }
        })
        .find(|f| !out_dir.join(f).exists())
        .ok_or_else(|| anyhow!("too many exports named {stem} in {}", out_dir.display()))?;
    let final_path = out_dir.join(&file_name);
    let staged = out_dir.join(format!(".{file_name}.part-{}", ulid::Ulid::generate()));
    if req.transparent
        && scene.page.background.is_some()
        && matches!(req.format, ExportFormat::Png | ExportFormat::Geotiff)
    {
        scene.to_mut().page.background = None;
    }
    let page_mm = [scene.page.width_mm, scene.page.height_mm];
    let scene_digest = scene.digest.clone();
    let dpi = req.dpi.unwrap_or(match req.format {
        ExportFormat::Geotiff => 200.0,
        _ => 150.0,
    });
    let res = (|| -> Result<ExportResult> {
        let (report, width, height, geotransform) = match req.format {
            ExportFormat::Pdf => (map::render_pdf(scene, &staged)?, None, None, None),
            ExportFormat::Svg => (map::render_svg(&scene, &staged)?, None, None, None),
            ExportFormat::Png => {
                let (w, h, r) = map::render_image(&scene, dpi, None, &staged)?;
                (r, Some(w), Some(h), None)
            }
            ExportFormat::Jpeg => {
                let (w, h, r) =
                    map::render_image(&scene, dpi, Some(req.quality.unwrap_or(90).clamp(1, 100)), &staged)?;
                (r, Some(w), Some(h), None)
            }
            ExportFormat::Geotiff => {
                let (w, h, r, gt) = geotiff(&scene, dpi, &staged)?;
                (r, Some(w), Some(h), Some(gt))
            }
        };
        let validated = validate(&staged, req.format, width, height, page_mm)?;
        Ok(ExportResult {
            path: final_path.clone(),
            file_name: file_name.clone(),
            format: req.format,
            bytes: std::fs::metadata(&staged)?.len(),
            mime: req.format.mime(),
            width,
            height,
            dpi: matches!(req.format, ExportFormat::Png | ExportFormat::Jpeg | ExportFormat::Geotiff)
                .then_some(dpi),
            page_mm,
            scene_digest,
            report,
            info: info.clone(),
            validated,
            geotransform,
        })
    })();
    match res {
        Ok(r) => {
            if final_path.exists() {
                let _ = std::fs::remove_file(&staged);
                bail!("{} appeared while exporting; export again", final_path.display());
            }
            std::fs::rename(&staged, &final_path).context("commit the export")?;
            Ok(r)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            Err(e)
        }
    }
}

/// GeoTIFF of the frame: RGBA, EPSG:3857, north-up only (a rotated frame cannot be expressed
/// as an axis-aligned georeferenced grid).
fn geotiff(scene: &MapScene, dpi: f64, out: &Path) -> Result<(u32, u32, RenderReport, [f64; 6])> {
    if scene.bearing_deg.rem_euclid(360.0).abs() > 1e-9
        && (scene.bearing_deg.rem_euclid(360.0) - 360.0).abs() > 1e-9
    {
        bail!("a georeferenced GeoTIFF needs a north-up map: set the layout bearing to 0");
    }
    let (w, h) = map::pixel_size(scene.frame.w_mm, scene.frame.h_mm, dpi)?;
    let mem = DriverManager::get_driver_by_name("MEM")?;
    let mut ds = mem.create_with_band_type::<u8, _>("", w as usize, h as usize, 4)?;
    let res_x = scene.frame.w_mm * scene.mpp_mm / w as f64;
    let res_y = scene.frame.h_mm * scene.mpp_mm / h as f64;
    let minx = scene.center[0] - scene.frame.w_mm / 2.0 * scene.mpp_mm;
    let maxy = scene.center[1] + scene.frame.h_mm / 2.0 * scene.mpp_mm;
    let gt = [minx, res_x, 0.0, maxy, 0.0, -res_y];
    ds.set_geo_transform(&gt)?;
    ds.set_spatial_ref(&SpatialRef::from_epsg(3857)?)?;
    let (_, _, rep) = map::render_rows(scene, dpi, true, 256, |y0, rows, rgba| {
        for c in 0..4 {
            let plane: Vec<u8> = rgba.iter().skip(c).step_by(4).copied().collect();
            let mut buf = Buffer::new((w as usize, rows as usize), plane);
            ds.rasterband(c + 1)?.write((0, y0 as isize), (w as usize, rows as usize), &mut buf)?;
        }
        Ok(())
    })?;
    {
        let mut a = ds.rasterband(4)?;
        a.set_color_interpretation(gdal::raster::ColorInterpretation::AlphaBand)?;
    }
    ds.set_metadata_item("SOLVOR_SCENE", &scene.digest, "")?;
    let gtiff = DriverManager::get_driver_by_name("GTiff")?;
    let co =
        RasterCreationOptions::from_iter(["TILED=YES", "COMPRESS=DEFLATE", "PHOTOMETRIC=RGB", "ALPHA=YES"]);
    ds.create_copy(&gtiff, out, &co)?;
    Ok((w, h, rep, gt))
}

/// Read the staged file back with independent decoders (GDAL for images, a header check for
/// PDF, an XML root check for SVG) and compare sizes.
fn validate(
    path: &Path,
    f: ExportFormat,
    w: Option<u32>,
    h: Option<u32>,
    [page_w_mm, page_h_mm]: [f64; 2],
) -> Result<serde_json::Value> {
    use serde_json::json;
    match f {
        ExportFormat::Pdf => {
            let pdf = std::fs::read(path)?;
            if !pdf.starts_with(b"%PDF-") {
                bail!("the PDF writer produced no PDF");
            }
            let want =
                [page_w_mm * solvor_print_export::PT_PER_MM, page_h_mm * solvor_print_export::PT_PER_MM];
            // Read the page's MediaBox back (Cairo may keep the page dictionary in a compressed
            // object stream, so inflate the streams until it is found).
            let stream =
                memmem::find(&pdf, b"/MediaBox").is_none().then(|| pdf_media_box_stream(&pdf)).flatten();
            let page = stream.as_deref().unwrap_or(&pdf);
            let i = memmem::find(page, b"/MediaBox").ok_or_else(|| anyhow!("the PDF has no MediaBox"))?;
            let rest = &page[i + 9..];
            let (a, b) = (memchr::memchr(b'[', rest).unwrap_or(0), memchr::memchr(b']', rest).unwrap_or(0));
            let nums: Vec<f64> = String::from_utf8_lossy(rest.get(a + 1..b).unwrap_or_default())
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            if nums.len() != 4
                || (nums[2] - nums[0] - want[0]).abs() > 0.05
                || (nums[3] - nums[1] - want[1]).abs() > 0.05
            {
                bail!("the PDF page is {nums:?} pt, expected {:.2} × {:.2} pt", want[0], want[1]);
            }
            let count = |marker: &[u8]| {
                memmem::find_iter(&pdf, marker).count()
                    + stream.as_ref().map_or(0, |bytes| memmem::find_iter(bytes, marker).count())
            };
            let pages = count(b"/Type /Page").saturating_sub(count(b"/Type /Pages"));
            Ok(
                json!({"pdf": true, "bytes": pdf.len(), "mediaBoxPt": nums, "expectedPt": want, "pageObjects": pages}),
            )
        }
        ExportFormat::Svg => {
            let text = std::fs::read_to_string(path)?;
            if !text.contains("<svg") {
                bail!("the SVG writer produced no SVG");
            }
            // The root element's width and height, with their unit, must be this page in mm.
            let root = &text[text.find("<svg").unwrap_or(0)..];
            let root = &root[..root.find('>').unwrap_or(root.len())];
            let attr_mm = |name: &str| -> Option<f64> {
                let k = root.find(&format!(" {name}=\""))? + name.len() + 3;
                let v = &root[k..k + root[k..].find('"')?];
                let unit_at = v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len());
                let n: f64 = v[..unit_at].parse().ok()?;
                match &v[unit_at..] {
                    "mm" => Some(n),
                    "pt" => Some(n / solvor_print_export::PT_PER_MM),
                    "in" => Some(n * 25.4),
                    "cm" => Some(n * 10.0),
                    _ => None,
                }
            };
            let (w, h) = (page_w_mm, page_h_mm);
            let (aw, ah) = (attr_mm("width"), attr_mm("height"));
            if aw.is_none_or(|x| (x - w).abs() > 0.01) || ah.is_none_or(|x| (x - h).abs() > 0.01) {
                bail!("the SVG page is {aw:?} × {ah:?} mm, expected {w} × {h} mm ({root})");
            }
            Ok(json!({"svg": true, "pageMm": [w, h], "paths": text.matches("<path").count()}))
        }
        _ => {
            let ds = gdal::Dataset::open(path)
                .map_err(|e| anyhow!("the written image cannot be read back: {e}"))?;
            let (rw, rh) = ds.raster_size();
            if Some(rw as u32) != w || Some(rh as u32) != h {
                bail!("the written image is {rw} × {rh}, expected {:?} × {:?}", w, h);
            }
            let mut v = json!({"width": rw, "height": rh, "bands": ds.raster_count(), "driver": ds.driver().short_name()});
            if f == ExportFormat::Geotiff {
                v["geotransform"] = json!(ds.geo_transform()?);
                v["epsg"] = json!(ds.spatial_ref()?.auth_code().ok());
            }
            Ok(v)
        }
    }
}

/// Find a compressed page dictionary in Cairo's output when it isn't present in the raw bytes.
fn pdf_media_box_stream(pdf: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut at = 0;
    let mut buf = Vec::new();
    while let Some(k) = memmem::find(pdf.get(at..)?, b"stream") {
        let mut start = at + k + 6;
        if pdf.get(start) == Some(&b'\r') {
            start += 1;
        }
        if pdf.get(start) == Some(&b'\n') {
            start += 1;
        }
        let end = start + memmem::find(pdf.get(start..)?, b"endstream")?;
        let mut decoder = flate2::read::ZlibDecoder::new(&pdf[start..end]);
        buf.clear();
        let _ = decoder.read_to_end(&mut buf);
        if memmem::find(&buf, b"/MediaBox").is_some() {
            return Some(buf);
        }
        at = end + 9;
    }
    None
}

/// A low-resolution PNG preview of the same scene (bytes).
pub fn preview_png(scene: &MapScene, dpi: f64, work: &Path) -> Result<(Vec<u8>, RenderReport)> {
    std::fs::create_dir_all(work)?;
    let p = work.join(format!("preview-{}.png", ulid::Ulid::generate()));
    let (_, _, rep) = map::render_image(scene, dpi.clamp(20.0, 150.0), None, &p)?;
    let bytes = std::fs::read(&p)?;
    let _ = std::fs::remove_file(&p);
    Ok((bytes, rep))
}

// ------------------------------------------------------------------ host entry points

use serde_json::{Value, json};
use solvor_gis_engine::dataset::DataSet;

use crate::{blobs::Blobs, store::FeatureStore};

/// The layer a summary or chart reads: a public data-set layer or a project dataset.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SourceRef {
    #[serde(rename_all = "camelCase")]
    Public { logical_id: String },
    #[serde(rename_all = "camelCase")]
    Dataset { id: String },
}

fn public_file(ds: Option<&DataSet>, logical_id: &str) -> Result<(PathBuf, String)> {
    let ds = ds.ok_or_else(|| anyhow!("no public data set is installed"))?;
    let d = ds.dataset(logical_id).ok_or_else(|| anyhow!("{logical_id} is not in the installed data set"))?;
    let rel =
        d["features"]["path"].as_str().ok_or_else(|| anyhow!("{logical_id} has no features (tiles only)"))?;
    let (path, ..) = ds.file(rel).ok_or_else(|| anyhow!("{rel} is not available on this device"))?;
    Ok((path, d["features"]["layer"].as_str().unwrap_or_default().to_string()))
}

fn with_source<T>(
    store: &dyn FeatureStore,
    ds: Option<&DataSet>,
    sref: &SourceRef,
    f: impl FnOnce(&source::Source) -> Result<T>,
) -> Result<T> {
    match sref {
        SourceRef::Public { logical_id } => {
            let (path, layer) = public_file(ds, logical_id)?;
            f(&source::Source::File { path, layer })
        }
        SourceRef::Dataset { id } => {
            let rec = store.get(id)?;
            if rec.kind != crate::model::DatasetKind::Vector {
                bail!("{} is a raster; summaries and charts read vector attributes", rec.name);
            }
            f(&source::Source::Store(store, &rec))
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryRequest {
    pub source: SourceRef,
    pub field: String,
    #[serde(default)]
    pub normalize_by: Option<String>,
    #[serde(default)]
    pub filter: Vec<style::Condition>,
}

pub fn summary_for(
    store: &dyn FeatureStore,
    ds: Option<&DataSet>,
    req: &SummaryRequest,
) -> Result<stats::FieldSummary> {
    with_source(store, ds, &req.source, |s| {
        stats::summarize(s, &req.field, req.normalize_by.as_deref(), &req.filter)
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartRequest {
    pub source: SourceRef,
    #[serde(flatten)]
    pub aggregate: stats::AggregateRequest,
}

pub fn aggregate_for(
    store: &dyn FeatureStore,
    ds: Option<&DataSet>,
    req: &ChartRequest,
) -> Result<stats::Aggregate> {
    with_source(store, ds, &req.source, |s| stats::aggregate(s, &req.aggregate))
}

/// Everything a host passes to render a layout of a saved project document.
/// The basemap as drawn on screen (an online, offline-area or custom basemap), rendered by the
/// app for the frame of the layout and drawn under the project layers instead of the basemap of
/// the installed data.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BasemapImage {
    /// PNG, base64 (a `data:` URL is accepted).
    pub png: String,
    /// Web Mercator bounds of the image: [west, south, east, north] in metres.
    pub bounds: [f64; 4],
    #[serde(default)]
    pub attribution: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

pub struct LayoutJob<'a> {
    /// The on-screen basemap for this layout, when it is not the installed one.
    pub basemap: Option<&'a BasemapImage>,
    pub doc: &'a Value,
    pub revision: i64,
    pub layout_id: &'a str,
    pub dataset: Option<&'a DataSet>,
    pub store: &'a dyn FeatureStore,
    pub blobs: &'a Blobs,
    pub work: &'a Path,
}

fn scene_of(job: &LayoutJob, image_dpi: f64) -> Result<(MapScene, print::SceneInfo)> {
    print::build_scene(&print::PrintInputs {
        doc: job.doc,
        layout_id: job.layout_id,
        dataset: job.dataset,
        store: job.store,
        blobs: job.blobs,
        work: job.work,
        image_dpi,
        project_revision: job.revision,
        basemap_image: job.basemap,
    })
}

/// PNG preview of a layout (data URL), with the scene digest, render report and scene info.
pub fn layout_preview(job: &LayoutJob, dpi: f64) -> Result<Value> {
    use base64::Engine as _;
    let dpi = dpi.clamp(20.0, 150.0);
    let (scene, info) = scene_of(job, dpi)?;
    let (png, report) = preview_png(&scene, dpi, job.work)?;
    let prefix = "data:image/png;base64,";
    let mut data_url =
        String::with_capacity(prefix.len() + base64::encoded_len(png.len(), true).context("preview size")?);
    data_url.push_str(prefix);
    base64::engine::general_purpose::STANDARD.encode_string(&png, &mut data_url);
    Ok(json!({
        "dataUrl": data_url,
        "digest": scene.digest, "report": report, "info": info,
        "pageMm": [scene.page.width_mm, scene.page.height_mm], "dpi": dpi,
    }))
}

/// Export a layout to `out_dir` (staged, validated, committed).
pub fn layout_export(job: &LayoutJob, req: &ExportRequest, out_dir: &Path) -> Result<ExportResult> {
    let dpi = req.dpi.unwrap_or(150.0);
    let (scene, info) = scene_of(job, dpi.clamp(72.0, 300.0))?;
    let name = job.doc["layouts"]
        .as_array()
        .and_then(|a| a.iter().find(|l| l["id"] == job.layout_id))
        .and_then(|l| l["name"].as_str())
        .unwrap_or("map")
        .to_string();
    export_resolved_scene(Cow::Owned(scene), info, req, out_dir, &name)
}
