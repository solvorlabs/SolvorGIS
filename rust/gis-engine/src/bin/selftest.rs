//! `solvor-gis-selftest [--fixtures DIR] [--grids DIR] [--out FILE]`
//!
//! Prints a JSON report of the linked GDAL/PROJ/GEOS versions, available drivers and
//! decode checks. Exit code 0 when every required driver exists and every check passed.

use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let mut fixtures = PathBuf::from("fixtures");
    let mut grids: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--fixtures" => fixtures = args.next().map(PathBuf::from).expect("--fixtures DIR"),
            "--grids" => grids = args.next().map(PathBuf::from),
            "--out" => out = args.next().map(PathBuf::from),
            "--crs-probe" => {
                let arg = args.next().expect("--crs-probe <grid-dir|none>");
                let dir = (arg != "none").then(|| PathBuf::from(arg));
                let (x, y) = solvor_gis_engine::selftest::crs_probe(dir.as_deref())?;
                println!("{}", serde_json::json!({"x": x, "y": y}));
                return Ok(());
            }
            "--drivers" => {
                for d in solvor_gis_engine::selftest::list_drivers() {
                    println!("{}\t{}", d.name, d.long_name);
                }
                return Ok(());
            }
            other => anyhow::bail!("unknown argument {other}"),
        }
    }
    let grids = grids.unwrap_or_else(|| fixtures.join("large").join("data"));
    let scratch = std::env::temp_dir().join(format!("solvor-selftest-{}", std::process::id()));
    let report = solvor_gis_engine::selftest::run(&fixtures, Some(&grids), &scratch)?;
    let _ = std::fs::remove_dir_all(&scratch);
    let text = serde_json::to_string_pretty(&report)?;
    if let Some(out) = out {
        std::fs::write(&out, &text)?;
    }
    for c in &report.checks {
        eprintln!(
            "{} {:<40} {:>8.1} ms {}",
            if c.ok { "PASS" } else { "FAIL" },
            c.name,
            c.millis,
            c.error.clone().unwrap_or_default()
        );
    }
    eprintln!(
        "GDAL {} | PROJ {} | GEOS {} | {} drivers | missing required: {:?}",
        report.versions.gdal,
        report.versions.proj,
        report.versions.geos,
        report.driver_count,
        report.required_drivers_missing
    );
    if !report.passed {
        std::process::exit(1);
    }
    Ok(())
}
