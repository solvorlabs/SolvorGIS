//! Solvor working data (Phase 2): probing and import of files and services, the feature stores
//! (desktop GeoPackage, hosted PostGIS), editing with reversible patches, the restricted
//! expression language, CRS transformation with recorded pipelines, export, lineage, offline
//! packages and the PMTiles tooling they need. See docs/decisions/0015–0018.

pub mod blobs;
pub mod crs;
pub mod derive;
pub mod edit;
pub mod export;
pub mod expr;
pub mod geom;
pub mod gpkgblob;
pub mod import;
pub mod model;
pub mod probe;
pub mod query;
pub mod store;

pub use solvor_gis_engine::selftest::proj_version;
