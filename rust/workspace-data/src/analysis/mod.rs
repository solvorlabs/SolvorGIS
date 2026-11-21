//! Vector and density analysis (Phase 3, decision 0018).
//!
//! An analysis runs on *files*: every input is a GeoPackage layer, either an immutable public
//! data-set layer or a pinned snapshot of a user dataset written by the job runner. The result
//! is written to a GeoPackage (vector) or GeoTIFF (density). This keeps the engine independent
//! of the store, so the same code runs in-process or in an isolated worker process
//! ([`worker`](crate::jobs::worker)), on the desktop and on the hosted API.
//!
//! Metric work happens in one *working CRS* per job, chosen from the inputs' combined extent:
//! the UTM zone of its centre when the extent fits in a zone band, otherwise a Lambert azimuthal
//! equal-area projection centred on it. Point-to-point distances are geodesic (Karney).
//!
//! Choices that change results are never silently defaulted: when an invalid geometry, a point
//! on a polygon boundary, a dimensional collapse or a duplicate join key is met and no policy
//! was given, the run stops with a `choice_required` error naming the option to set.

// `JobError` carries message, action, parameter and choices together on purpose; it is only
// built on failure, so its size does not matter on the hot path.
#![allow(clippy::result_large_err)]

pub mod cluster;
pub mod density;
pub mod geodesic;
pub mod io;
pub mod join;
pub mod location;
pub mod overlay;
pub mod raster;
pub mod terrain;
pub mod tools;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::model::FieldDef;
pub use raster::{
    Resampling,
    georef::Gcp,
    ops::{ChangeMethod, ClassRange, IndexKind, MosaicMethod, TempUnit, Unmatched},
    sensor::{Scaling, Sensor},
    zonal::ZonalRule,
};
pub use terrain::{VerticalUnits, surface::SlopeUnits};

/// Input names of list inputs (`inputs[0]` is `a`, …), as used by the raster calculator.
pub const LETTERS: [&str; 16] =
    ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p"];

/// Version of the analysis engine recorded in job results and recipes.
pub const ENGINE_VERSION: &str = concat!("solvor-analysis/", env!("CARGO_PKG_VERSION"));

/// Engine identity for reproducibility: Solvor engine version plus the GDAL and GEOS builds.
pub fn engine_id() -> String {
    let geos = gdal::version::version_info("BUILD_INFO")
        .lines()
        .find_map(|l| l.strip_prefix("GEOS_VERSION="))
        .unwrap_or("?")
        .to_string();
    format!("{ENGINE_VERSION} gdal/{} geos/{geos}", gdal::version::version_info("RELEASE_NAME"))
}

/// Where an input comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum InputRef {
    /// A user dataset in the project, pinned to a revision when the job is submitted.
    Dataset {
        id: String,
        #[serde(default)]
        revision: Option<i64>,
        #[serde(default)]
        name: Option<String>,
    },
    /// A public data-set layer, pinned to the data-set version.
    Public {
        logical_id: String,
        #[serde(default)]
        version: Option<String>,
    },
    /// The output of an earlier step of the same chain.
    Step { step: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OverlayMode {
    /// Every piece of both layers: overlaps carry both attribute sets.
    Union,
    /// The input layer split by the overlay layer.
    Identity,
    /// The parts covered by exactly one of the layers.
    SymmetricDifference,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JoinPredicate {
    Intersects,
    /// Target within the join feature.
    Within,
    /// Target contains the join feature.
    Contains,
    /// Within `distanceM` metres (working CRS).
    Dwithin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cardinality {
    /// One row per target: the match with the largest overlap (polygons), longest shared length
    /// (lines), or the nearest / lowest-id match (points).
    OneToOne,
    /// One row per (target, match) pair.
    OneToMany,
    /// One row per target with `join_count` and the requested aggregates.
    Summary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Kernel {
    #[default]
    Quartic,
    Gaussian,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AggFn {
    Count,
    Sum,
    Mean,
    Min,
    Max,
    First,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Aggregate {
    #[serde(default)]
    pub field: Option<String>,
    #[serde(rename = "fn")]
    pub func: AggFn,
}

/// The tool and its own parameters (`tool` tag, camelCase fields).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ToolSpec {
    Buffer {
        input: InputRef,
        distance_m: f64,
        #[serde(default = "default_segments")]
        segments: u32,
        #[serde(default)]
        dissolve: bool,
    },
    Dissolve {
        input: InputRef,
        #[serde(default)]
        by: Vec<String>,
        #[serde(default)]
        aggregates: Vec<Aggregate>,
    },
    Clip {
        input: InputRef,
        clip: InputRef,
    },
    Intersection {
        input: InputRef,
        overlay: InputRef,
    },
    Difference {
        input: InputRef,
        overlay: InputRef,
    },
    Overlay {
        input: InputRef,
        overlay: InputRef,
        mode: OverlayMode,
    },
    PointInPolygon {
        points: InputRef,
        polygons: InputRef,
        /// Output the polygons with a `point_count` instead of the points.
        #[serde(default)]
        summary: bool,
    },
    SpatialJoin {
        target: InputRef,
        join: InputRef,
        predicate: JoinPredicate,
        #[serde(default)]
        distance_m: Option<f64>,
        cardinality: Cardinality,
        #[serde(default = "yes")]
        keep_unmatched: bool,
        #[serde(default)]
        aggregates: Vec<Aggregate>,
    },
    AttributeJoin {
        target: InputRef,
        join: InputRef,
        target_key: String,
        join_key: String,
        #[serde(default = "yes")]
        keep_unmatched: bool,
    },
    Nearest {
        input: InputRef,
        near: InputRef,
        #[serde(default = "one")]
        k: usize,
        #[serde(default)]
        max_distance_m: Option<f64>,
    },
    Proximity {
        input: InputRef,
        near: InputRef,
        distance_m: f64,
    },
    Centroid {
        input: InputRef,
        /// Point guaranteed inside the feature instead of the geometric centroid.
        #[serde(default)]
        inside: bool,
    },
    Dbscan {
        input: InputRef,
        eps_m: f64,
        min_points: usize,
        /// Partition size in metres (default: one partition up to 200 000 points).
        #[serde(default)]
        tile_m: Option<f64>,
    },
    Kde {
        input: InputRef,
        bandwidth_m: f64,
        cell_m: f64,
        #[serde(default)]
        kernel: Kernel,
        #[serde(default)]
        weight_field: Option<String>,
        #[serde(default)]
        mask: Option<InputRef>,
        /// [w, s, e, n] in EPSG:4326; default: the points' extent grown by the bandwidth.
        #[serde(default)]
        extent: Option<[f64; 4]>,
    },
    // ---------------------------------------------------------------- rasters (Phase 4)
    /// Per-pixel expression over rasters `a`, `b`, … (see `raster::calc`).
    RasterCalc {
        inputs: Vec<InputRef>,
        expression: String,
        #[serde(default)]
        unit: Option<String>,
    },
    /// Spectral index with the sensor's band mapping and an optional cloud mask.
    Index {
        input: InputRef,
        index: IndexKind,
        #[serde(default)]
        sensor: Option<Sensor>,
        /// Role → band overrides (e.g. `{"nir": "B8A"}`).
        #[serde(default)]
        bands: std::collections::BTreeMap<String, String>,
        #[serde(default = "yes")]
        cloud_mask: bool,
        /// Separate quality raster (SCL / QA_PIXEL) when not a band of the input.
        #[serde(default)]
        qa: Option<InputRef>,
        #[serde(default)]
        qa_classes: Option<Vec<u16>>,
    },
    CloudMask {
        input: InputRef,
        #[serde(default)]
        qa: Option<InputRef>,
        #[serde(default)]
        sensor: Option<Sensor>,
        #[serde(default)]
        qa_classes: Option<Vec<u16>>,
    },
    /// Band selection and order (composites).
    Bands {
        input: InputRef,
        bands: Vec<String>,
    },
    Resample {
        input: InputRef,
        /// New cell size in the (new) CRS units.
        #[serde(default)]
        cell_size: Option<f64>,
        #[serde(default)]
        crs: Option<String>,
        #[serde(default)]
        method: Option<Resampling>,
    },
    Mosaic {
        inputs: Vec<InputRef>,
        #[serde(default)]
        method: MosaicMethod,
    },
    ClipRaster {
        input: InputRef,
        #[serde(default)]
        clip: Option<InputRef>,
        /// [w, s, e, n] in EPSG:4326.
        #[serde(default)]
        bbox: Option<[f64; 4]>,
        /// Cut the grid to the clip area (otherwise keep the extent and mask).
        #[serde(default = "yes")]
        crop: bool,
        /// Mask the inside instead of the outside.
        #[serde(default)]
        invert: bool,
    },
    Zonal {
        zones: InputRef,
        raster: InputRef,
        #[serde(default)]
        band: Option<String>,
        rule: ZonalRule,
    },
    Reclassify {
        input: InputRef,
        #[serde(default)]
        band: Option<String>,
        classes: Vec<ClassRange>,
        #[serde(default)]
        unmatched: Unmatched,
    },
    WeightedOverlay {
        inputs: Vec<InputRef>,
        weights: Vec<f64>,
        #[serde(default)]
        normalize: bool,
    },
    Georeference {
        input: InputRef,
        gcps: Vec<Gcp>,
        gcp_crs: String,
        #[serde(default)]
        order: Option<u8>,
        #[serde(default)]
        method: Option<Resampling>,
        #[serde(default)]
        target_crs: Option<String>,
        /// Preview: limit the output to this many pixels on its longer side.
        #[serde(default)]
        max_size: Option<usize>,
    },
    SurfaceTemperature {
        input: InputRef,
        #[serde(default)]
        qa: Option<InputRef>,
        #[serde(default)]
        units: TempUnit,
        #[serde(default = "yes")]
        cloud_mask: bool,
    },
    Change {
        before: InputRef,
        after: InputRef,
        #[serde(default)]
        band: Option<String>,
        method: ChangeMethod,
        #[serde(default)]
        threshold: Option<f64>,
    },
    TimeSeries {
        inputs: Vec<InputRef>,
        /// [lon, lat] to sample (or `zone`).
        #[serde(default)]
        at: Option<[f64; 2]>,
        #[serde(default)]
        zone: Option<InputRef>,
        #[serde(default)]
        band: Option<String>,
        #[serde(default)]
        index: Option<IndexKind>,
        #[serde(default = "yes")]
        cloud_mask: bool,
        /// Date of each input (filled from the datasets at submission).
        #[serde(default)]
        dates: Vec<Option<String>>,
        #[serde(default)]
        from: Option<String>,
        #[serde(default)]
        to: Option<String>,
        /// Dates with more than this fraction of invalid pixels become gaps.
        #[serde(default)]
        max_invalid: Option<f64>,
    },
    // ---------------------------------------------------------------- terrain (Phase 5)
    Slope {
        input: InputRef,
        #[serde(default)]
        units: SlopeUnits,
    },
    Aspect {
        input: InputRef,
    },
    Hillshade {
        input: InputRef,
        #[serde(default = "default_azimuth")]
        azimuth: f64,
        #[serde(default = "default_altitude")]
        altitude: f64,
        #[serde(default = "unit_f64")]
        z_factor: f64,
    },
    Contours {
        input: InputRef,
        interval: f64,
        #[serde(default)]
        base: f64,
    },
    FillSinks {
        input: InputRef,
        #[serde(default)]
        memory_mb: Option<u64>,
    },
    FlowDirection {
        input: InputRef,
        #[serde(default)]
        memory_mb: Option<u64>,
    },
    FlowAccumulation {
        input: InputRef,
        #[serde(default)]
        memory_mb: Option<u64>,
    },
    Watershed {
        input: InputRef,
        /// [lon, lat] of the outlet.
        outlet: [f64; 2],
        #[serde(default = "default_snap")]
        snap_m: f64,
        #[serde(default)]
        memory_mb: Option<u64>,
    },
    Streams {
        input: InputRef,
        threshold_cells: u32,
        #[serde(default)]
        memory_mb: Option<u64>,
    },
    /// Origin–destination travel matrix over the routing graph (Phase 6).
    OdMatrix {
        origins: InputRef,
        destinations: InputRef,
        #[serde(default)]
        mode: crate::location::routing::Mode,
        #[serde(default)]
        objective: crate::location::routing::Objective,
        /// Field naming origins and destinations in the output (default: feature id).
        #[serde(default)]
        label_field: Option<String>,
    },
    /// Isochrone polygons (approximate contours) around one origin.
    Isochrone {
        /// [lon, lat]
        origin: [f64; 2],
        #[serde(default)]
        mode: crate::location::routing::Mode,
        /// Minutes (time) or kilometres (distance), ascending.
        contours: Vec<f64>,
        #[serde(default)]
        by_distance: bool,
    },
    /// Exact service area: reachable road edges up to each contour, optionally as a footprint.
    ServiceArea {
        origin: [f64; 2],
        #[serde(default)]
        mode: crate::location::routing::Mode,
        contours: Vec<f64>,
        #[serde(default)]
        by_distance: bool,
        /// Buffer (m) turning reached edges into a polygon footprint per contour.
        #[serde(default)]
        footprint_m: Option<f64>,
    },
    /// Estimated population inside polygons (WorldPop, count-preserving rule).
    Population {
        zones: InputRef,
        #[serde(default)]
        year: Option<u32>,
        #[serde(default)]
        fields: Vec<String>,
    },
    /// WorldPop count or density map for a year and field.
    PopulationMap {
        #[serde(default)]
        year: Option<u32>,
        #[serde(default = "total_field")]
        field: String,
        #[serde(default)]
        style: crate::location::population::PopStyle,
    },
}

fn total_field() -> String {
    "total".into()
}

fn default_azimuth() -> f64 {
    315.0
}
fn default_altitude() -> f64 {
    45.0
}
fn unit_f64() -> f64 {
    1.0
}
fn default_snap() -> f64 {
    100.0
}

fn default_segments() -> u32 {
    8
}
fn yes() -> bool {
    true
}
fn one() -> usize {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InvalidPolicy {
    Repair,
    Skip,
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoundaryPolicy {
    Include,
    Exclude,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollapsePolicy {
    /// Drop results of a lower dimension than the input (e.g. a polygon touching the clip edge).
    Drop,
    /// Keep them (the output layer then holds mixed geometry types).
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DuplicatePolicy {
    First,
    All,
    Fail,
}

/// Options shared by every tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    /// Attribute filter (expression language) on the primary input.
    #[serde(default)]
    pub filter: Option<String>,
    /// Attribute filters on the other inputs, by input name (e.g. `{"clip": "\"name\" = 'Delft'"}`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub filters: std::collections::BTreeMap<String, String>,
    /// Only use input features intersecting this [w, s, e, n] box (EPSG:4326).
    #[serde(default)]
    pub aoi: Option<[f64; 4]>,
    #[serde(default)]
    pub invalid: Option<InvalidPolicy>,
    #[serde(default)]
    pub boundary: Option<BoundaryPolicy>,
    #[serde(default)]
    pub collapse: Option<CollapsePolicy>,
    #[serde(default)]
    pub duplicates: Option<DuplicatePolicy>,
    /// Snap results to this grid (metres in the working CRS).
    #[serde(default)]
    pub grid_m: Option<f64>,
    /// Prefix for fields taken from the second layer (default `j_`).
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub output_name: Option<String>,
    /// How rasters on another grid are resampled onto the result grid (asked when needed).
    #[serde(default)]
    pub resampling: Option<Resampling>,
    /// How stored reflectance becomes physical values when a file has no scale/offset.
    #[serde(default)]
    pub scaling: Option<Scaling>,
    /// Vertical units of a DEM when the file does not record them.
    #[serde(default)]
    pub vertical_units: Option<VerticalUnits>,
}

/// A complete analysis request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisSpec {
    #[serde(flatten)]
    pub tool: ToolSpec,
    #[serde(default)]
    pub options: Options,
}

impl ToolSpec {
    pub fn name(&self) -> &'static str {
        match self {
            ToolSpec::Buffer { .. } => "buffer",
            ToolSpec::Dissolve { .. } => "dissolve",
            ToolSpec::Clip { .. } => "clip",
            ToolSpec::Intersection { .. } => "intersection",
            ToolSpec::Difference { .. } => "difference",
            ToolSpec::Overlay { .. } => "overlay",
            ToolSpec::PointInPolygon { .. } => "pointInPolygon",
            ToolSpec::SpatialJoin { .. } => "spatialJoin",
            ToolSpec::AttributeJoin { .. } => "attributeJoin",
            ToolSpec::Nearest { .. } => "nearest",
            ToolSpec::Proximity { .. } => "proximity",
            ToolSpec::Centroid { .. } => "centroid",
            ToolSpec::Dbscan { .. } => "dbscan",
            ToolSpec::Kde { .. } => "kde",
            ToolSpec::RasterCalc { .. } => "rasterCalc",
            ToolSpec::Index { .. } => "index",
            ToolSpec::CloudMask { .. } => "cloudMask",
            ToolSpec::Bands { .. } => "bands",
            ToolSpec::Resample { .. } => "resample",
            ToolSpec::Mosaic { .. } => "mosaic",
            ToolSpec::ClipRaster { .. } => "clipRaster",
            ToolSpec::Zonal { .. } => "zonal",
            ToolSpec::Reclassify { .. } => "reclassify",
            ToolSpec::WeightedOverlay { .. } => "weightedOverlay",
            ToolSpec::Georeference { .. } => "georeference",
            ToolSpec::SurfaceTemperature { .. } => "surfaceTemperature",
            ToolSpec::Change { .. } => "change",
            ToolSpec::TimeSeries { .. } => "timeSeries",
            ToolSpec::Slope { .. } => "slope",
            ToolSpec::Aspect { .. } => "aspect",
            ToolSpec::Hillshade { .. } => "hillshade",
            ToolSpec::Contours { .. } => "contours",
            ToolSpec::FillSinks { .. } => "fillSinks",
            ToolSpec::FlowDirection { .. } => "flowDirection",
            ToolSpec::FlowAccumulation { .. } => "flowAccumulation",
            ToolSpec::Watershed { .. } => "watershed",
            ToolSpec::Streams { .. } => "streams",
            ToolSpec::OdMatrix { .. } => "odMatrix",
            ToolSpec::Isochrone { .. } => "isochrone",
            ToolSpec::ServiceArea { .. } => "serviceArea",
            ToolSpec::Population { .. } => "population",
            ToolSpec::PopulationMap { .. } => "populationMap",
        }
    }

    /// True for inputs that must be rasters (all others are vector layers).
    pub fn raster_input(&self, name: &str) -> bool {
        match self {
            ToolSpec::ClipRaster { .. } => name != "clip",
            ToolSpec::Zonal { .. } => name == "raster",
            ToolSpec::TimeSeries { .. } => name != "zone",
            t => t.is_raster_tool(),
        }
    }

    pub fn is_raster_tool(&self) -> bool {
        !matches!(
            self,
            ToolSpec::Buffer { .. }
                | ToolSpec::Dissolve { .. }
                | ToolSpec::Clip { .. }
                | ToolSpec::Intersection { .. }
                | ToolSpec::Difference { .. }
                | ToolSpec::Overlay { .. }
                | ToolSpec::PointInPolygon { .. }
                | ToolSpec::SpatialJoin { .. }
                | ToolSpec::AttributeJoin { .. }
                | ToolSpec::Nearest { .. }
                | ToolSpec::Proximity { .. }
                | ToolSpec::Centroid { .. }
                | ToolSpec::Dbscan { .. }
                | ToolSpec::Kde { .. }
                | ToolSpec::OdMatrix { .. }
                | ToolSpec::Isochrone { .. }
                | ToolSpec::ServiceArea { .. }
                | ToolSpec::Population { .. }
        )
    }

    /// True for tools that need the routing graph.
    pub fn needs_routing(&self) -> bool {
        matches!(self, ToolSpec::OdMatrix { .. } | ToolSpec::Isochrone { .. } | ToolSpec::ServiceArea { .. })
    }

    /// True for tools that need the population product.
    pub fn needs_population(&self) -> bool {
        matches!(self, ToolSpec::Population { .. } | ToolSpec::PopulationMap { .. })
    }

    /// Named inputs, the primary input first.
    pub fn inputs(&self) -> Vec<(&'static str, &InputRef)> {
        match self {
            ToolSpec::Buffer { input, .. }
            | ToolSpec::Dissolve { input, .. }
            | ToolSpec::Centroid { input, .. }
            | ToolSpec::Dbscan { input, .. } => vec![("input", input)],
            ToolSpec::Clip { input, clip } => vec![("input", input), ("clip", clip)],
            ToolSpec::Intersection { input, overlay }
            | ToolSpec::Difference { input, overlay }
            | ToolSpec::Overlay { input, overlay, .. } => vec![("input", input), ("overlay", overlay)],
            ToolSpec::PointInPolygon { points, polygons, .. } => {
                vec![("points", points), ("polygons", polygons)]
            }
            ToolSpec::SpatialJoin { target, join, .. } | ToolSpec::AttributeJoin { target, join, .. } => {
                vec![("target", target), ("join", join)]
            }
            ToolSpec::Nearest { input, near, .. } | ToolSpec::Proximity { input, near, .. } => {
                vec![("input", input), ("near", near)]
            }
            ToolSpec::Kde { input, mask, .. } => {
                let mut v = vec![("input", input)];
                if let Some(m) = mask {
                    v.push(("mask", m));
                }
                v
            }
            ToolSpec::RasterCalc { inputs, .. }
            | ToolSpec::Mosaic { inputs, .. }
            | ToolSpec::WeightedOverlay { inputs, .. } => {
                inputs.iter().zip(LETTERS).map(|(r, n)| (n, r)).collect()
            }
            ToolSpec::TimeSeries { inputs, zone, .. } => {
                let mut v: Vec<(&'static str, &InputRef)> =
                    inputs.iter().zip(LETTERS).map(|(r, n)| (n, r)).collect();
                if let Some(z) = zone {
                    v.push(("zone", z));
                }
                v
            }
            ToolSpec::Index { input, qa, .. }
            | ToolSpec::CloudMask { input, qa, .. }
            | ToolSpec::SurfaceTemperature { input, qa, .. } => {
                let mut v = vec![("input", input)];
                if let Some(q) = qa {
                    v.push(("qa", q));
                }
                v
            }
            ToolSpec::Bands { input, .. }
            | ToolSpec::Resample { input, .. }
            | ToolSpec::Reclassify { input, .. }
            | ToolSpec::Georeference { input, .. }
            | ToolSpec::Slope { input, .. }
            | ToolSpec::Aspect { input }
            | ToolSpec::Hillshade { input, .. }
            | ToolSpec::Contours { input, .. }
            | ToolSpec::FillSinks { input, .. }
            | ToolSpec::FlowDirection { input, .. }
            | ToolSpec::FlowAccumulation { input, .. }
            | ToolSpec::Watershed { input, .. }
            | ToolSpec::Streams { input, .. } => vec![("input", input)],
            ToolSpec::ClipRaster { input, clip, .. } => {
                let mut v = vec![("input", input)];
                if let Some(c) = clip {
                    v.push(("clip", c));
                }
                v
            }
            ToolSpec::Zonal { zones, raster, .. } => vec![("zones", zones), ("raster", raster)],
            ToolSpec::Change { before, after, .. } => vec![("before", before), ("after", after)],
            ToolSpec::OdMatrix { origins, destinations, .. } => {
                vec![("origins", origins), ("destinations", destinations)]
            }
            ToolSpec::Population { zones, .. } => vec![("zones", zones)],
            ToolSpec::Isochrone { .. } | ToolSpec::ServiceArea { .. } | ToolSpec::PopulationMap { .. } => {
                vec![]
            }
        }
    }

    /// Mutable access to the inputs (the runner pins revisions and resolves chain steps).
    pub fn inputs_mut(&mut self) -> Vec<&mut InputRef> {
        match self {
            ToolSpec::Buffer { input, .. }
            | ToolSpec::Dissolve { input, .. }
            | ToolSpec::Centroid { input, .. }
            | ToolSpec::Dbscan { input, .. } => vec![input],
            ToolSpec::Clip { input, clip } => vec![input, clip],
            ToolSpec::Intersection { input, overlay }
            | ToolSpec::Difference { input, overlay }
            | ToolSpec::Overlay { input, overlay, .. } => vec![input, overlay],
            ToolSpec::PointInPolygon { points, polygons, .. } => vec![points, polygons],
            ToolSpec::SpatialJoin { target, join, .. } | ToolSpec::AttributeJoin { target, join, .. } => {
                vec![target, join]
            }
            ToolSpec::Nearest { input, near, .. } | ToolSpec::Proximity { input, near, .. } => {
                vec![input, near]
            }
            ToolSpec::Kde { input, mask, .. } => {
                let mut v = vec![input];
                if let Some(m) = mask.as_mut() {
                    v.push(m);
                }
                v
            }
            ToolSpec::RasterCalc { inputs, .. }
            | ToolSpec::Mosaic { inputs, .. }
            | ToolSpec::WeightedOverlay { inputs, .. } => inputs.iter_mut().collect(),
            ToolSpec::TimeSeries { inputs, zone, .. } => {
                let mut v: Vec<&mut InputRef> = inputs.iter_mut().collect();
                if let Some(z) = zone.as_mut() {
                    v.push(z);
                }
                v
            }
            ToolSpec::Index { input, qa, .. }
            | ToolSpec::CloudMask { input, qa, .. }
            | ToolSpec::SurfaceTemperature { input, qa, .. } => {
                let mut v = vec![input];
                if let Some(q) = qa.as_mut() {
                    v.push(q);
                }
                v
            }
            ToolSpec::Bands { input, .. }
            | ToolSpec::Resample { input, .. }
            | ToolSpec::Reclassify { input, .. }
            | ToolSpec::Georeference { input, .. }
            | ToolSpec::Slope { input, .. }
            | ToolSpec::Aspect { input }
            | ToolSpec::Hillshade { input, .. }
            | ToolSpec::Contours { input, .. }
            | ToolSpec::FillSinks { input, .. }
            | ToolSpec::FlowDirection { input, .. }
            | ToolSpec::FlowAccumulation { input, .. }
            | ToolSpec::Watershed { input, .. }
            | ToolSpec::Streams { input, .. } => vec![input],
            ToolSpec::ClipRaster { input, clip, .. } => {
                let mut v = vec![input];
                if let Some(c) = clip.as_mut() {
                    v.push(c);
                }
                v
            }
            ToolSpec::Zonal { zones, raster, .. } => vec![zones, raster],
            ToolSpec::Change { before, after, .. } => vec![before, after],
            ToolSpec::OdMatrix { origins, destinations, .. } => vec![origins, destinations],
            ToolSpec::Population { zones, .. } => vec![zones],
            ToolSpec::Isochrone { .. } | ToolSpec::ServiceArea { .. } | ToolSpec::PopulationMap { .. } => {
                vec![]
            }
        }
    }

    pub fn produces_raster(&self) -> bool {
        match self {
            ToolSpec::Kde { .. } | ToolSpec::PopulationMap { .. } => true,
            ToolSpec::Zonal { .. }
            | ToolSpec::TimeSeries { .. }
            | ToolSpec::Contours { .. }
            | ToolSpec::Watershed { .. }
            | ToolSpec::Streams { .. } => false,
            t => t.is_raster_tool(),
        }
    }
}

/// A resolved input: a GeoPackage layer on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerFile {
    pub path: PathBuf,
    pub layer: String,
    /// Human-readable name for messages and default output names.
    pub label: String,
}

/// A suggested value for an option the run needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// A typed job error with a readable message and the next step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct JobError {
    /// invalid_input | invalid_crs | invalid_geometry | choice_required | offline_coverage |
    /// disk_space | missing_resource | dependency_failed | cancelled | interrupted | lease_lost | internal
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default)]
    pub retryable: bool,
    /// For `choice_required`: the option to set (e.g. `options.invalid`) and its values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
}

impl JobError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            action: None,
            retryable: false,
            param: None,
            choices: vec![],
        }
    }
    pub fn action(mut self, a: impl Into<String>) -> Self {
        self.action = Some(a.into());
        self
    }
    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }
    pub fn cancelled() -> Self {
        Self::new("cancelled", "the job was cancelled").retryable()
    }
    pub fn choice(param: &str, message: impl Into<String>, choices: &[(&str, &str)]) -> Self {
        Self {
            code: "choice_required".into(),
            message: message.into(),
            action: Some(format!("Choose a value for {param} and run again.")),
            retryable: true,
            param: Some(param.into()),
            choices: choices.iter().map(|(v, l)| Choice { value: (*v).into(), label: (*l).into() }).collect(),
        }
    }
    /// Classify an arbitrary error (typed errors pass through).
    pub fn from_anyhow(e: &anyhow::Error) -> Self {
        if let Some(j) = e.downcast_ref::<JobError>() {
            return j.clone();
        }
        let msg = format!("{e:#}");
        let lower = msg.to_ascii_lowercase();
        if lower.contains("no space") || lower.contains("disk full") || lower.contains("not enough space") {
            Self::new("disk_space", msg)
                .action("Free disk space or lower the scratch use (smaller area or coarser cells).")
        } else if lower.contains("crs") || lower.contains("coordinate reference") || lower.contains("proj") {
            Self::new("invalid_crs", msg).action("Check the coordinate reference system of the inputs.")
        } else {
            Self::new("internal", msg)
        }
    }
}

/// Progress as work done of a total; `total` is `None` when unknown (indeterminate).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
    pub stage: String,
}

/// Cancellation, progress and scratch space for one run.
pub struct Ctx {
    cancel: Arc<AtomicBool>,
    progress: Box<dyn FnMut(&Progress) + Send>,
    pub scratch: PathBuf,
    pub scratch_budget: u64,
    last: Progress,
}

impl Ctx {
    pub fn new(
        cancel: Arc<AtomicBool>,
        scratch: PathBuf,
        scratch_budget: u64,
        progress: Box<dyn FnMut(&Progress) + Send>,
    ) -> Self {
        Self { cancel, progress, scratch, scratch_budget, last: Progress::default() }
    }
    /// For tests: never cancelled, progress discarded.
    pub fn quiet(scratch: PathBuf) -> Self {
        Self::new(Arc::new(AtomicBool::new(false)), scratch, u64::MAX, Box::new(|_| {}))
    }
    /// A safe boundary: stop here when cancellation was requested.
    pub fn check(&self) -> Result<(), JobError> {
        if self.cancel.load(Ordering::Relaxed) { Err(JobError::cancelled()) } else { Ok(()) }
    }
    pub fn stage(&mut self, stage: &str, total: Option<u64>) {
        self.last = Progress { done: 0, total, stage: stage.into() };
        (self.progress)(&self.last);
    }
    /// Report work done and check for cancellation.
    pub fn step(&mut self, done: u64) -> Result<(), JobError> {
        self.last.done = done;
        (self.progress)(&self.last);
        self.check()
    }
    /// Fail with `disk_space` when the scratch directory grew past the budget.
    pub fn check_scratch(&self) -> Result<(), JobError> {
        let used = dir_size(&self.scratch);
        if used > self.scratch_budget {
            return Err(JobError::new(
                "disk_space",
                format!(
                    "the job needs more scratch space than its budget ({} MB used, {} MB allowed)",
                    used >> 20,
                    self.scratch_budget >> 20
                ),
            )
            .action("Use a smaller area or coarser cells, or raise the scratch budget."));
        }
        Ok(())
    }
}

/// Bytes used by a directory tree (missing directory: 0).
pub fn dir_size(p: &std::path::Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// What a run produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunOutput {
    /// "vector" or "raster".
    pub kind: String,
    pub path: PathBuf,
    pub layer: String,
    pub feature_count: u64,
    pub geometry_type: String,
    pub fields: Vec<FieldDef>,
    /// Output CRS definition (the primary input's CRS for vectors, the working CRS for rasters).
    pub crs: String,
    pub working_crs: String,
    /// Order-independent content digest of the result (reproducibility checks).
    pub digest: String,
    /// Tool-specific counts (matched, unmatched, duplicates, dropped collapses, repaired…).
    pub stats: Map<String, Value>,
    pub warnings: Vec<String>,
}

/// Resolved request handed to the engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerJob {
    pub spec: AnalysisSpec,
    pub inputs: std::collections::BTreeMap<String, LayerFile>,
    pub output_dir: PathBuf,
    pub scratch_budget: u64,
    /// Routing graph and population product, when the tool needs them.
    #[serde(default)]
    pub resources: crate::location::Resources,
}

/// Run an analysis on resolved inputs.
pub fn run(job: &WorkerJob, ctx: &mut Ctx) -> Result<RunOutput, JobError> {
    std::fs::create_dir_all(&job.output_dir).map_err(|e| JobError::from_anyhow(&e.into()))?;
    let input = |name: &str| -> Result<&LayerFile, JobError> {
        job.inputs
            .get(name)
            .ok_or_else(|| JobError::new("missing_resource", format!("input '{name}' was not resolved")))
    };
    let o = &job.spec.options;
    let out = |ctx: &mut Ctx, res: Result<RunOutput, JobError>| {
        ctx.check()?;
        res
    };
    let r = match &job.spec.tool {
        ToolSpec::Buffer { distance_m, segments, dissolve, .. } => {
            overlay::buffer(input("input")?, *distance_m, *segments, *dissolve, o, &job.output_dir, ctx)
        }
        ToolSpec::Dissolve { by, aggregates, .. } => {
            overlay::dissolve(input("input")?, by, aggregates, o, &job.output_dir, ctx)
        }
        ToolSpec::Clip { .. } => overlay::clip(input("input")?, input("clip")?, o, &job.output_dir, ctx),
        ToolSpec::Intersection { .. } => overlay::overlay(
            input("input")?,
            input("overlay")?,
            overlay::Op::Intersection,
            o,
            &job.output_dir,
            ctx,
        ),
        ToolSpec::Difference { .. } => overlay::overlay(
            input("input")?,
            input("overlay")?,
            overlay::Op::Difference,
            o,
            &job.output_dir,
            ctx,
        ),
        ToolSpec::Overlay { mode, .. } => overlay::overlay(
            input("input")?,
            input("overlay")?,
            overlay::Op::Mode(*mode),
            o,
            &job.output_dir,
            ctx,
        ),
        ToolSpec::PointInPolygon { summary, .. } => {
            join::point_in_polygon(input("points")?, input("polygons")?, *summary, o, &job.output_dir, ctx)
        }
        ToolSpec::SpatialJoin { predicate, distance_m, cardinality, keep_unmatched, aggregates, .. } => {
            join::spatial_join(
                input("target")?,
                input("join")?,
                &join::SpatialJoinParams {
                    predicate: *predicate,
                    distance_m: *distance_m,
                    cardinality: *cardinality,
                    keep_unmatched: *keep_unmatched,
                    aggregates: aggregates.clone(),
                },
                o,
                &job.output_dir,
                ctx,
            )
        }
        ToolSpec::AttributeJoin { target_key, join_key, keep_unmatched, .. } => join::attribute_join(
            input("target")?,
            input("join")?,
            target_key,
            join_key,
            *keep_unmatched,
            o,
            &job.output_dir,
            ctx,
        ),
        ToolSpec::Nearest { k, max_distance_m, .. } => {
            join::nearest(input("input")?, input("near")?, *k, *max_distance_m, o, &job.output_dir, ctx)
        }
        ToolSpec::Proximity { distance_m, .. } => {
            join::proximity(input("input")?, input("near")?, *distance_m, o, &job.output_dir, ctx)
        }
        ToolSpec::Centroid { inside, .. } => {
            join::centroids(input("input")?, *inside, o, &job.output_dir, ctx)
        }
        ToolSpec::Dbscan { eps_m, min_points, tile_m, .. } => {
            cluster::dbscan(input("input")?, *eps_m, *min_points, *tile_m, o, &job.output_dir, ctx)
        }
        ToolSpec::Kde { bandwidth_m, cell_m, kernel, weight_field, extent, .. } => density::kde(
            input("input")?,
            job.inputs.get("mask"),
            &density::KdeParams {
                bandwidth_m: *bandwidth_m,
                cell_m: *cell_m,
                kernel: *kernel,
                weight_field: weight_field.clone(),
                extent: *extent,
            },
            o,
            &job.output_dir,
            ctx,
        ),
        ToolSpec::OdMatrix { mode, objective, label_field, .. } => location::od_matrix(
            input("origins")?,
            input("destinations")?,
            *mode,
            *objective,
            label_field.as_deref(),
            &job.resources,
            o,
            &job.output_dir,
            ctx,
        ),
        ToolSpec::Isochrone { origin, mode, contours, by_distance } => {
            location::isochrone(*origin, *mode, contours, *by_distance, &job.resources, &job.output_dir, ctx)
        }
        ToolSpec::ServiceArea { origin, mode, contours, by_distance, footprint_m } => location::service_area(
            *origin,
            *mode,
            contours,
            *by_distance,
            *footprint_m,
            &job.resources,
            &job.output_dir,
            ctx,
        ),
        ToolSpec::Population { year, fields, .. } => {
            let product = location::population_product(&job.resources)?;
            crate::location::population::estimate(
                input("zones")?,
                product,
                *year,
                fields,
                o,
                &job.output_dir,
                ctx,
            )
        }
        ToolSpec::PopulationMap { year, field, style } => {
            let product = location::population_product(&job.resources)?;
            crate::location::population::map(product, *year, field, *style, o.aoi, &job.output_dir, ctx)
        }
        tool => run_raster(job, tool, ctx),
    };
    out(ctx, r)
}

fn run_raster(job: &WorkerJob, tool: &ToolSpec, ctx: &mut Ctx) -> Result<RunOutput, JobError> {
    use raster::{georef, ops, series, zonal};
    let o = &job.spec.options;
    let dir = &job.output_dir;
    let input = |name: &str| -> Result<&LayerFile, JobError> {
        job.inputs
            .get(name)
            .ok_or_else(|| JobError::new("missing_resource", format!("input '{name}' was not resolved")))
    };
    let list =
        |n: usize| -> Result<Vec<&LayerFile>, JobError> { LETTERS[..n].iter().map(|l| input(l)).collect() };
    let spectral = |sensor: &Option<Sensor>,
                    bands: &std::collections::BTreeMap<String, String>,
                    cloud: bool,
                    qa: &Option<Vec<u16>>| ops::Spectral {
        sensor: *sensor,
        bands: bands.clone(),
        cloud_mask: cloud,
        qa_classes: qa.clone(),
    };
    let none = std::collections::BTreeMap::new();
    match tool {
        ToolSpec::RasterCalc { inputs, expression, unit } => {
            ops::raster_calc(&list(inputs.len())?, expression, unit.as_deref(), o, dir, ctx)
        }
        ToolSpec::Index { index, sensor, bands, cloud_mask, qa_classes, .. } => ops::index(
            input("input")?,
            job.inputs.get("qa"),
            *index,
            &spectral(sensor, bands, *cloud_mask, qa_classes),
            o,
            dir,
            ctx,
        ),
        ToolSpec::CloudMask { sensor, qa_classes, .. } => ops::cloud_mask(
            input("input")?,
            job.inputs.get("qa"),
            &spectral(sensor, &none, true, qa_classes),
            o,
            dir,
            ctx,
        ),
        ToolSpec::Bands { bands, .. } => ops::bands(input("input")?, bands, o, dir, ctx),
        ToolSpec::Resample { cell_size, crs, method, .. } => {
            ops::resample(input("input")?, *cell_size, crs.as_deref(), *method, o, dir, ctx)
        }
        ToolSpec::Mosaic { inputs, method } => ops::mosaic(&list(inputs.len())?, *method, o, dir, ctx),
        ToolSpec::ClipRaster { bbox, crop, invert, .. } => {
            ops::clip(input("input")?, job.inputs.get("clip"), *bbox, *crop, *invert, o, dir, ctx)
        }
        ToolSpec::Zonal { band, rule, .. } => {
            zonal::zonal(input("zones")?, input("raster")?, band.as_deref(), *rule, o, dir, ctx)
        }
        ToolSpec::Reclassify { band, classes, unmatched, .. } => {
            ops::reclassify(input("input")?, band.as_deref(), classes, *unmatched, o, dir, ctx)
        }
        ToolSpec::WeightedOverlay { inputs, weights, normalize } => {
            ops::weighted_overlay(&list(inputs.len())?, weights, *normalize, o, dir, ctx)
        }
        ToolSpec::Georeference { gcps, gcp_crs, order, method, target_crs, max_size, .. } => {
            georef::georeference(
                input("input")?,
                gcps,
                gcp_crs,
                *order,
                *method,
                target_crs.as_deref(),
                *max_size,
                dir,
                ctx,
            )
        }
        ToolSpec::SurfaceTemperature { units, cloud_mask, .. } => ops::surface_temperature(
            input("input")?,
            job.inputs.get("qa"),
            *units,
            &spectral(&None, &none, *cloud_mask, &None),
            o,
            dir,
            ctx,
        ),
        ToolSpec::Change { band, method, threshold, .. } => {
            ops::change(input("before")?, input("after")?, band.as_deref(), *method, *threshold, o, dir, ctx)
        }
        ToolSpec::TimeSeries {
            inputs, at, band, index, cloud_mask, dates, from, to, max_invalid, ..
        } => series::time_series(
            &list(inputs.len())?,
            job.inputs.get("zone"),
            &series::SeriesParams {
                at: *at,
                band: band.as_deref(),
                index: *index,
                spectral: spectral(&None, &none, *cloud_mask, &None),
                dates,
                from: from.as_deref(),
                to: to.as_deref(),
                max_invalid: *max_invalid,
            },
            o,
            dir,
            ctx,
        ),
        ToolSpec::Slope { units, .. } => {
            terrain::surface::surface(input("input")?, terrain::surface::Surface::Slope(*units), o, dir, ctx)
        }
        ToolSpec::Aspect { .. } => {
            terrain::surface::surface(input("input")?, terrain::surface::Surface::Aspect, o, dir, ctx)
        }
        ToolSpec::Hillshade { azimuth, altitude, z_factor, .. } => terrain::surface::surface(
            input("input")?,
            terrain::surface::Surface::Hillshade {
                azimuth: *azimuth,
                altitude: *altitude,
                z_factor: *z_factor,
            },
            o,
            dir,
            ctx,
        ),
        ToolSpec::Contours { interval, base, .. } => {
            terrain::contour::contours(input("input")?, *interval, *base, o, dir, ctx)
        }
        ToolSpec::FillSinks { memory_mb, .. } => terrain::hydro::raster_output(
            input("input")?,
            terrain::hydro::HydroOutput::Filled,
            *memory_mb,
            o,
            dir,
            ctx,
        ),
        ToolSpec::FlowDirection { memory_mb, .. } => terrain::hydro::raster_output(
            input("input")?,
            terrain::hydro::HydroOutput::Direction,
            *memory_mb,
            o,
            dir,
            ctx,
        ),
        ToolSpec::FlowAccumulation { memory_mb, .. } => terrain::hydro::raster_output(
            input("input")?,
            terrain::hydro::HydroOutput::Accumulation,
            *memory_mb,
            o,
            dir,
            ctx,
        ),
        ToolSpec::Watershed { outlet, snap_m, memory_mb, .. } => {
            terrain::hydro::watershed(input("input")?, *outlet, *snap_m, *memory_mb, o, dir, ctx)
        }
        ToolSpec::Streams { threshold_cells, memory_mb, .. } => {
            terrain::hydro::streams(input("input")?, *threshold_cells, *memory_mb, o, dir, ctx)
        }
        _ => Err(JobError::new("internal", format!("{} is not a raster tool", tool.name()))),
    }
}
