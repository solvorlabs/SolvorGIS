//! Solvor GIS engine.
//!
//! Includes the native toolchain proof: `selftest` lists the GDAL drivers that
//! are actually available in the packaged runtime, decodes one sample per required
//! format, verifies georeferenced raster round-trips and checks offline CRS grids.
//! Native handles stay inside this crate; callers receive serializable reports.

pub mod dataset;
pub mod elevation;
pub mod geometry;
pub mod query;
pub mod selftest;

/// Versions of the linked native libraries.
#[derive(Debug, serde::Serialize)]
pub struct NativeVersions {
    pub gdal: String,
    pub proj: String,
    pub geos: String,
}

pub fn native_versions() -> NativeVersions {
    let gdal = gdal::version::version_info("RELEASE_NAME");
    let (pmaj, pmin, ppatch) = selftest::proj_version();
    let geos = gdal::version::version_info("BUILD_INFO")
        .lines()
        .find_map(|l| l.strip_prefix("GEOS_VERSION=").map(str::to_string))
        .unwrap_or_else(|| "unknown".into());
    NativeVersions { gdal, proj: format!("{pmaj}.{pmin}.{ppatch}"), geos }
}
