//! Serializable records shared by every store and transport.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
    Integer,
    Real,
    Text,
    Boolean,
    Date,
    DateTime,
}

impl FieldType {
    pub fn sqlite(self) -> &'static str {
        match self {
            FieldType::Integer | FieldType::Boolean => "INTEGER",
            FieldType::Real => "REAL",
            FieldType::Text | FieldType::Date | FieldType::DateTime => "TEXT",
        }
    }
    pub fn postgres(self) -> &'static str {
        match self {
            FieldType::Integer => "BIGINT",
            FieldType::Real => "DOUBLE PRECISION",
            FieldType::Text => "TEXT",
            FieldType::Boolean => "BOOLEAN",
            FieldType::Date => "DATE",
            FieldType::DateTime => "TIMESTAMPTZ",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldDef {
    /// Column name (unique, case-insensitive; never `fid` or `geom`).
    pub name: String,
    #[serde(rename = "type")]
    pub ty: FieldType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatasetKind {
    Vector,
    Raster,
}

/// Raster payload of a raster dataset (a COG in the blob store or the hosted data dir).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterInfo {
    /// sha256 of the COG file.
    pub sha256: String,
    pub bytes: u64,
    pub width: usize,
    pub height: usize,
    pub bands: usize,
    pub data_type: String,
    pub nodata: Option<f64>,
    /// Pixel size in CRS units [x, y].
    pub resolution: [f64; 2],
    /// Per-band [min, max] used for display stretching.
    pub stats: Vec<[f64; 2]>,
    /// Band descriptions (e.g. `B04`, `SCL`, `ST_B10`); empty strings when the file has none.
    #[serde(default)]
    pub band_names: Vec<String>,
    /// Per-band [scale, offset] turning stored values into physical values (`[1, 0]` when none).
    #[serde(default)]
    pub scale_offset: Vec<[f64; 2]>,
    /// Per-band [2nd, 98th] percentile of the stored values (default display stretch).
    #[serde(default)]
    pub percentiles: Vec<[f64; 2]>,
    /// Physical unit of the values when known (e.g. `K`, `°C`, `NDVI`, `people`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// When a dataset's content is valid, in UTC (decision 0019).
///
/// Either the whole dataset has one instant or interval (`start`/`end`, e.g. a satellite scene
/// or a forecast run), or each row carries its own time in `field` (and optionally `end_field`).
/// Times are RFC 3339 strings normalised to `YYYY-MM-DDTHH:MM:SSZ`, so they also sort as text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// Row start-time field (text, normalised UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Row end-time field (exclusive), when rows cover an interval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_field: Option<String>,
    /// observation | forecast | reanalysis | imagery | derived
    pub product: String,
    /// Issue time of a forecast run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issued: Option<String>,
    /// Readable label shown next to the layer (e.g. "ERA5 reanalysis (modelled, not observed)").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// One step of a dataset's provenance chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineageStep {
    /// ingest | copy | reproject | repair | simplify | derive | export | refresh | snapshot
    pub op: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub detail: Map<String, Value>,
}

impl LineageStep {
    pub fn new(op: &str, detail: Value) -> Self {
        Self { op: op.into(), at: now(), detail: detail.as_object().cloned().unwrap_or_default() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatasetRecord {
    pub id: String,
    pub name: String,
    pub kind: DatasetKind,
    /// OGR geometry type name of the layer (Point, LineString, Polygon, Multi*, Geometry), or "None".
    pub geometry_type: String,
    /// EPSG code when the CRS has an authority match.
    pub epsg: Option<i32>,
    /// Full CRS definition (WKT2).
    pub crs_wkt: String,
    pub crs_name: String,
    pub fields: Vec<FieldDef>,
    pub revision: i64,
    pub feature_count: i64,
    /// [west, south, east, north] in EPSG:4326.
    pub bbox: Option<[f64; 4]>,
    pub lineage: Vec<LineageStep>,
    /// For service-backed snapshots: the source definition and refresh state.
    #[serde(default)]
    pub source: Value,
    #[serde(default)]
    pub raster: Option<RasterInfo>,
    /// Validity time of the content (time slider, temporal filters, time series).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<TimeInfo>,
    pub created_at: String,
    pub updated_at: String,
}

impl DatasetRecord {
    pub fn field(&self, name: &str) -> Option<&FieldDef> {
        self.fields.iter().find(|f| f.name == name)
    }
}

/// A feature as stored: geometry as ISO WKB in the dataset CRS.
#[derive(Debug, Clone, PartialEq)]
pub struct Feature {
    pub fid: i64,
    pub wkb: Option<Vec<u8>>,
    pub props: Map<String, Value>,
}

/// A feature to insert (fid assigned by the store unless `fid` is set, e.g. on undo).
#[derive(Debug, Clone, PartialEq)]
pub struct NewFeature {
    pub fid: Option<i64>,
    pub wkb: Option<Vec<u8>>,
    pub props: Map<String, Value>,
}

/// One row-level issue found while importing or validating.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    /// 1-based source row / feature number when known.
    pub row: Option<u64>,
    pub field: Option<String>,
    /// error (row skipped) | warning (row kept)
    pub severity: String,
    pub message: String,
}

impl Issue {
    pub fn error(row: Option<u64>, field: Option<&str>, msg: impl Into<String>) -> Self {
        Self { row, field: field.map(str::to_string), severity: "error".into(), message: msg.into() }
    }
    pub fn warning(row: Option<u64>, field: Option<&str>, msg: impl Into<String>) -> Self {
        Self { row, field: field.map(str::to_string), severity: "warning".into(), message: msg.into() }
    }
}

pub fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn new_id() -> String {
    ulid::Ulid::generate().to_string().to_lowercase()
}

/// Table name of a dataset in either store.
pub fn table_name(id: &str) -> String {
    format!("ud_{}", id.to_lowercase())
}

/// Quote an SQL identifier (SQLite and PostgreSQL).
pub fn qi(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Make field names safe and unique: trimmed, non-empty, at most 63 bytes, never `fid`/`geom`,
/// unique case-insensitively.
pub fn sanitize_field_names(names: &[String]) -> Vec<String> {
    let mut used: Vec<String> = vec!["fid".into(), "geom".into()];
    names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let mut base: String = n.trim().chars().filter(|c| !c.is_control()).collect();
            if base.is_empty() {
                base = format!("field_{}", i + 1);
            }
            while base.len() > 60 {
                base.pop();
            }
            let mut cand = base.clone();
            let mut k = 2;
            while used.iter().any(|u| u.eq_ignore_ascii_case(&cand)) {
                cand = format!("{base}_{k}");
                k += 1;
            }
            used.push(cand.clone());
            cand
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_names_are_unique_and_safe() {
        let n = sanitize_field_names(&["fid".into(), "Name".into(), "name".into(), "".into(), "geom".into()]);
        assert_eq!(n, vec!["fid_2", "Name", "name_2", "field_4", "geom_2"]);
    }
}
