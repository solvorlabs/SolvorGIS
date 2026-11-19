//! `solvor-print-proof <scene.json> <font.ttf> <out-dir> <mode>`
//!
//! mode = vector  : PDF + SVG
//!        a3      : PNG at 300 dpi (A3 page), 256-row bands
//!        a3-jpeg : baseline JPEG at 300 dpi (A3 page), 256-row bands
//!        large   : PNG at the DPI that yields ~180 megapixels, 256-row bands
//! Prints a JSON result line including peak process memory. Each mode runs in its
//! own process so peak-memory figures are independent.

use std::path::PathBuf;

use anyhow::{Context, Result};
use solvor_print_export::{RasterFormat, Resources, Scene, memory, render_pdf, render_raster, render_svg};

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    anyhow::ensure!(
        a.len() == 5,
        "usage: solvor-print-proof <scene.json> <font.ttf> <out-dir> <vector|a3|a3-jpeg|large>"
    );
    let scene_path = PathBuf::from(&a[1]);
    let font = PathBuf::from(&a[2]);
    let out = PathBuf::from(&a[3]);
    std::fs::create_dir_all(&out)?;
    let scene: Scene = serde_json::from_str(&std::fs::read_to_string(&scene_path).context("read scene")?)?;
    let res = Resources::load(&scene, scene_path.parent().unwrap(), &font)?;
    let baseline = memory::sample();
    let t = std::time::Instant::now();
    let result = match a[4].as_str() {
        "vector" => {
            render_pdf(&scene, &res, &out.join("proof.pdf"))?;
            render_svg(&scene, &res, &out.join("proof.svg"))?;
            serde_json::json!({
                "pdf_bytes": std::fs::metadata(out.join("proof.pdf"))?.len(),
                "svg_bytes": std::fs::metadata(out.join("proof.svg"))?.len(),
            })
        }
        "a3" => {
            let png = render_raster(&scene, &res, 300.0, 256, RasterFormat::Png, &out.join("a3-300dpi.png"))?;
            serde_json::json!({"png": png})
        }
        "a3-jpeg" => {
            let jpg = render_raster(
                &scene,
                &res,
                300.0,
                256,
                RasterFormat::Jpeg { quality: 90 },
                &out.join("a3-300dpi.jpg"),
            )?;
            serde_json::json!({"jpeg": jpg})
        }
        "large" => {
            // Choose the DPI giving roughly 180 megapixels for this page size.
            let area_in2 = (scene.page.width_mm / 25.4) * (scene.page.height_mm / 25.4);
            let dpi = (180.0e6 / area_in2).sqrt().floor();
            let png = render_raster(&scene, &res, dpi, 256, RasterFormat::Png, &out.join("large.png"))?;
            serde_json::json!({"dpi": dpi, "png": png})
        }
        other => anyhow::bail!("unknown mode {other}"),
    };
    let peak = memory::sample();
    println!(
        "{}",
        serde_json::json!({
            "mode": a[4], "seconds": t.elapsed().as_secs_f64(), "result": result,
            "memory_before_render": baseline, "memory_after_render": peak,
        })
    );
    Ok(())
}
