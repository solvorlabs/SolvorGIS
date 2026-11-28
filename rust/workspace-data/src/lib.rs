//! Solvor working data (Phase 2): probing and import of files and services, the feature stores
//! (desktop GeoPackage, hosted PostGIS), editing with reversible patches, the restricted
//! expression language, CRS transformation with recorded pipelines, export, lineage, offline
//! packages and the PMTiles tooling they need. Phase 4 adds rasters, imagery, weather and
//! the time model. See docs/decisions/0015–0019.

pub mod analysis;
pub mod basemaps;
pub mod blobs;
pub mod cartography;
pub mod crs;
pub mod derive;
pub mod edit;
pub mod eo;
pub mod export;
pub mod expr;
pub mod geom;
pub mod gpkgblob;
pub mod import;
pub mod jobs;
pub mod location;
pub mod model;
pub mod net;
pub mod package;
pub mod toolpack;
pub mod pmtiles;
pub mod probe;
pub mod query;
pub mod raster;
pub mod services;
pub mod store;
pub mod terrain;
pub mod time;
pub mod weather;
pub mod xml;

pub use solvor_gis_engine::selftest::proj_version;
