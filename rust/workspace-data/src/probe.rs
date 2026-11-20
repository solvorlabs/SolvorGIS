//! Content probing and the import preview.
//!
//! The driver is identified by GDAL from the content, and only allowlisted drivers are
//! accepted. Archives are read through `/vsizip/` within their own scope. Local reads run with
//! the network blocked (a dead HTTP proxy), so a KML network link or a remote reference inside a
//! file cannot reach out. A Shapefile is usable only when its `.shp/.shx/.dbf` components
//! resolve. The preview is bounded: a few sample rows, plus empty/invalid counts over at most
//! `SCAN_LIMIT` features.

use std::{
    collections::HashSet,
    ffi::{CStr, CString},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    Dataset, DatasetOptions, GdalOpenFlags, Metadata,
    vector::{FieldValue, LayerAccess, OGRFieldType},
};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    crs::{self, CrsInfo},
    model::{FieldDef, FieldType, Issue, sanitize_field_names},
};

pub const VECTOR_DRIVERS: &[&str] = &[
    "GeoJSON",
    "GeoJSONSeq",
    "GPKG",
    "ESRI Shapefile",
    "CSV",
    "XLSX",
    "LIBKML",
    "KML",
    "Parquet",
    "FlatGeobuf",
];
pub const RASTER_DRIVERS: &[&str] = &["GTiff", "JP2OpenJPEG"];
pub const SCAN_LIMIT: u64 = 10_000;
pub const SAMPLE_ROWS: usize = 10;
pub const MAX_ARCHIVE_ENTRIES: usize = 2_000;
pub const MAX_ARCHIVE_BYTES: u64 = 8 << 30;

const DATA_EXTS: &[&str] = &[
    "shp", "gpkg", "geojson", "json", "geojsonl", "kml", "kmz", "csv", "tsv", "xlsx", "tif", "tiff", "jp2",
    "parquet", "fgb",
];

/// Blocks network access from GDAL on this thread while alive.
pub struct NetworkBlock;

impl NetworkBlock {
    pub fn new() -> Self {
        let _ = gdal::config::set_thread_local_config_option("GDAL_HTTP_PROXY", "127.0.0.1:9");
        let _ = gdal::config::set_thread_local_config_option("GDAL_HTTP_TIMEOUT", "2");
        NetworkBlock
    }
}

impl Default for NetworkBlock {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for NetworkBlock {
    fn drop(&mut self) {
        let _ = gdal::config::clear_thread_local_config_option("GDAL_HTTP_PROXY");
        let _ = gdal::config::clear_thread_local_config_option("GDAL_HTTP_TIMEOUT");
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TabularMapping {
    pub columns: Vec<String>,
    pub x_column: Option<String>,
    pub y_column: Option<String>,
    pub wkt_column: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerProbe {
    /// Stable key for the import request: `<path>|<layer>`.
    pub key: String,
    /// GDAL path (may be a `/vsizip/` path inside an archive).
    pub path: String,
    pub layer: String,
    pub driver: String,
    pub geometry_type: String,
    pub feature_count: Option<u64>,
    pub crs: Option<CrsInfo>,
    /// [w, s, e, n] in EPSG:4326 when the CRS is known.
    pub bbox: Option<[f64; 4]>,
    pub fields: Vec<FieldDef>,
    /// Original source field names, in the same order as `fields`.
    pub source_fields: Vec<String>,
    pub sample: Vec<Map<String, Value>>,
    pub checked: u64,
    pub empty_geometries: u64,
    pub invalid_geometries: u64,
    pub tabular: Option<TabularMapping>,
    /// Suggested destination layer name.
    pub destination: String,
    pub encoding: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterProbe {
    pub key: String,
    pub path: String,
    pub driver: String,
    pub width: usize,
    pub height: usize,
    pub bands: usize,
    pub data_type: String,
    pub nodata: Option<f64>,
    pub crs: Option<CrsInfo>,
    pub bbox: Option<[f64; 4]>,
    pub resolution: [f64; 2],
    pub is_cog: bool,
    pub overviews: usize,
    pub compression: Option<String>,
    /// Acquisition / creation dates found in the metadata (empty when the source has none).
    pub dates: Vec<String>,
    pub destination: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    pub source: String,
    pub bytes: u64,
    pub layers: Vec<LayerProbe>,
    pub rasters: Vec<RasterProbe>,
    pub issues: Vec<Issue>,
}

fn ext_of(p: &str) -> String {
    Path::new(p).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn stem_of(p: &str) -> String {
    let name = Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or("layer");
    let s = name.split('.').next().unwrap_or(name);
    if s.is_empty() { "layer".into() } else { s.to_string() }
}

fn vsi_read_dir_recursive(path: &str) -> Vec<String> {
    let Ok(c) = CString::new(path) else { return vec![] };
    let mut out = Vec::new();
    // SAFETY: returns a NULL-terminated string list we free with CSLDestroy.
    unsafe {
        let list = gdal_sys::VSIReadDirRecursive(c.as_ptr());
        if !list.is_null() {
            let mut i = 0;
            loop {
                let p = *list.add(i);
                if p.is_null() {
                    break;
                }
                out.push(CStr::from_ptr(p).to_string_lossy().into_owned());
                i += 1;
            }
            gdal_sys::CSLDestroy(list);
        }
    }
    out
}

fn vsi_size(path: &str) -> Option<u64> {
    let c = CString::new(path).ok()?;
    // Seek to the end rather than VSIStatL: the stat struct's layout differs between platform
    // bindings (no `st_size` field in the Linux `stat64` binding).
    // SAFETY: the handle is checked for null and closed before returning.
    unsafe {
        let f = gdal_sys::VSIFOpenL(c.as_ptr(), c"rb".as_ptr());
        if f.is_null() {
            return None;
        }
        let size = (gdal_sys::VSIFSeekL(f, 0, 2) == 0).then(|| gdal_sys::VSIFTellL(f));
        gdal_sys::VSIFCloseL(f);
        size
    }
}

/// Data files inside an archive, scope-checked. Shapefile components are reported via the .shp.
pub fn archive_members(archive: &Path, issues: &mut Vec<Issue>) -> Result<Vec<String>> {
    let base = format!("/vsizip/{}", archive.to_string_lossy().replace('\\', "/"));
    let entries = vsi_read_dir_recursive(&base);
    if entries.is_empty() {
        bail!("the archive is empty or not a readable ZIP file");
    }
    if entries.len() > MAX_ARCHIVE_ENTRIES {
        bail!("the archive has {} entries; at most {MAX_ARCHIVE_ENTRIES} are accepted", entries.len());
    }
    let mut total = 0u64;
    let mut out = Vec::new();
    for e in &entries {
        let norm = e.replace('\\', "/");
        if norm.starts_with('/') || norm.split('/').any(|s| s == "..") || norm.contains(':') {
            bail!("the archive contains an unsafe path ({e}) and was rejected");
        }
        if norm.ends_with('/') {
            continue;
        }
        let full = format!("{base}/{norm}");
        total += vsi_size(&full).unwrap_or(0);
        if total > MAX_ARCHIVE_BYTES {
            bail!("the archive expands to more than {} GiB", MAX_ARCHIVE_BYTES >> 30);
        }
        if norm.split('/').any(|s| s.starts_with("__MACOSX") || s.starts_with('.')) {
            continue;
        }
        let x = ext_of(&norm);
        if x == "zip" {
            issues.push(Issue::warning(None, None, format!("nested archive {norm} was not opened")));
        } else if DATA_EXTS.contains(&x.as_str()) {
            out.push(full);
        }
    }
    // A data member must resolve its shapefile siblings inside the archive.
    let names: HashSet<String> = entries.iter().map(|e| e.replace('\\', "/").to_ascii_lowercase()).collect();
    out.retain(|full| {
        if ext_of(full) != "shp" {
            return true;
        }
        let rel = full[base.len() + 1..].to_ascii_lowercase();
        let stem = &rel[..rel.len() - 4];
        let missing: Vec<&str> =
            ["shx", "dbf"].into_iter().filter(|x| !names.contains(&format!("{stem}.{x}"))).collect();
        if !missing.is_empty() {
            issues.push(Issue::error(
                None,
                None,
                format!("{rel}: the Shapefile is missing .{} and cannot be read", missing.join(" and .")),
            ));
            return false;
        }
        if !names.contains(&format!("{stem}.prj")) {
            issues.push(Issue::warning(
                None,
                None,
                format!("{rel}: no .prj file, so the coordinate reference system is unknown"),
            ));
        }
        true
    });
    Ok(out)
}

/// Local Shapefile sibling check.
fn shapefile_components(shp: &Path, issues: &mut Vec<Issue>) -> bool {
    let dir = shp.parent().unwrap_or(Path::new("."));
    let stem = shp.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    let present: HashSet<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(|s| s.to_ascii_lowercase()))
        .collect();
    let missing: Vec<&str> =
        ["shx", "dbf"].into_iter().filter(|x| !present.contains(&format!("{stem}.{x}"))).collect();
    if !missing.is_empty() {
        issues.push(Issue::error(
            None,
            None,
            format!("{stem}.shp: missing .{} (add the companion files)", missing.join(" and .")),
        ));
        return false;
    }
    if !present.contains(&format!("{stem}.prj")) {
        issues.push(Issue::warning(
            None,
            None,
            format!("{stem}.shp: no .prj file, so the coordinate reference system is unknown"),
        ));
    }
    true
}

pub fn field_type_of(t: OGRFieldType::Type, subtype: gdal_sys::OGRFieldSubType::Type) -> FieldType {
    match t {
        OGRFieldType::OFTInteger | OGRFieldType::OFTInteger64 => {
            if subtype == gdal_sys::OGRFieldSubType::OFSTBoolean {
                FieldType::Boolean
            } else {
                FieldType::Integer
            }
        }
        OGRFieldType::OFTReal => FieldType::Real,
        OGRFieldType::OFTDate => FieldType::Date,
        OGRFieldType::OFTDateTime => FieldType::DateTime,
        _ => FieldType::Text,
    }
}

/// Source field names and types of a layer (subtype-aware: boolean integers become Boolean).
pub fn layer_fields<L: LayerAccess>(layer: &L) -> (Vec<String>, Vec<FieldType>) {
    let mut names = Vec::new();
    let mut types = Vec::new();
    // SAFETY: valid layer handle; field definitions are owned by the layer definition.
    unsafe {
        let defn = gdal_sys::OGR_L_GetLayerDefn(layer.c_layer());
        for i in 0..gdal_sys::OGR_FD_GetFieldCount(defn) {
            let fd = gdal_sys::OGR_FD_GetFieldDefn(defn, i);
            names.push(CStr::from_ptr(gdal_sys::OGR_Fld_GetNameRef(fd)).to_string_lossy().into_owned());
            types.push(field_type_of(gdal_sys::OGR_Fld_GetType(fd), gdal_sys::OGR_Fld_GetSubType(fd)));
        }
    }
    (names, types)
}

/// A feature's geometry, treating GDAL's null-handle placeholder as no geometry.
pub fn feature_geometry<'a>(f: &'a gdal::vector::Feature) -> Option<&'a gdal::vector::Geometry> {
    // SAFETY: only inspects the handle pointer.
    f.geometry().filter(|g| !unsafe { g.c_geometry() }.is_null())
}

/// A feature's field as JSON; unset and NULL fields are both `null`.
pub fn feature_field(f: &gdal::vector::Feature, i: usize, ty: FieldType) -> Value {
    // SAFETY: valid feature handle; index comes from the layer definition.
    if unsafe { gdal_sys::OGR_F_IsFieldSetAndNotNull(f.c_feature(), i as i32) } == 0 {
        return Value::Null;
    }
    field_value_json(f.field(i).ok().flatten(), ty)
}

pub fn field_value_json(v: Option<FieldValue>, ty: FieldType) -> Value {
    let Some(v) = v else { return Value::Null };
    let raw = match v {
        FieldValue::IntegerValue(i) => Value::Number(i.into()),
        FieldValue::Integer64Value(i) => Value::Number(i.into()),
        FieldValue::RealValue(r) => serde_json::Number::from_f64(r).map(Value::Number).unwrap_or(Value::Null),
        FieldValue::StringValue(s) => Value::String(s),
        FieldValue::DateValue(d) => Value::String(d.format("%Y-%m-%d").to_string()),
        FieldValue::DateTimeValue(d) => {
            Value::String(d.with_timezone(&chrono::Utc).format("%Y-%m-%dT%H:%M:%SZ").to_string())
        }
        FieldValue::IntegerListValue(l) => Value::String(serde_json::to_string(&l).unwrap_or_default()),
        FieldValue::Integer64ListValue(l) => Value::String(serde_json::to_string(&l).unwrap_or_default()),
        FieldValue::RealListValue(l) => Value::String(serde_json::to_string(&l).unwrap_or_default()),
        FieldValue::StringListValue(l) => Value::String(serde_json::to_string(&l).unwrap_or_default()),
    };
    match (ty, raw) {
        (FieldType::Boolean, Value::Number(n)) => Value::Bool(n.as_i64().unwrap_or(0) != 0),
        (_, r) => r,
    }
}

pub fn open_vector(path: &str, driver_hint: Option<&str>) -> Result<Dataset> {
    let x = ext_of(path);
    let opts: Vec<&str> = match x.as_str() {
        "csv" | "tsv" => {
            vec!["AUTODETECT_TYPE=YES", "EMPTY_STRING_AS_NULL=YES", "KEEP_GEOM_COLUMNS=YES", "HEADERS=YES"]
        }
        "xlsx" => vec!["FIELD_TYPES=AUTO", "HEADERS=FORCE"],
        _ => vec![],
    };
    let drivers: Vec<&str> = match (driver_hint, x.as_str()) {
        (Some(d), _) => vec![d],
        (None, "kml") => vec!["KML", "LIBKML"],
        _ => VECTOR_DRIVERS.to_vec(),
    };
    Dataset::open_ex(
        path,
        DatasetOptions {
            open_flags: GdalOpenFlags::GDAL_OF_VECTOR | GdalOpenFlags::GDAL_OF_READONLY,
            allowed_drivers: Some(&drivers),
            open_options: if opts.is_empty() { None } else { Some(&opts) },
            ..Default::default()
        },
    )
    .map_err(|_| anyhow!("{} is not a supported vector format", display_name(path)))
}

pub fn open_raster(path: &str) -> Result<Dataset> {
    Dataset::open_ex(
        path,
        DatasetOptions {
            open_flags: GdalOpenFlags::GDAL_OF_RASTER | GdalOpenFlags::GDAL_OF_READONLY,
            allowed_drivers: Some(RASTER_DRIVERS),
            ..Default::default()
        },
    )
    .map_err(|_| anyhow!("{} is not a supported raster format", display_name(path)))
}

pub fn display_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

const X_NAMES: &[&str] = &[
    "lon",
    "lng",
    "long",
    "longitude",
    "x",
    "easting",
    "east",
    "xcoord",
    "x_coord",
    "lon_dd",
    "longitude_dd",
    "decimallongitude",
];
const Y_NAMES: &[&str] = &[
    "lat",
    "latitude",
    "y",
    "northing",
    "north",
    "ycoord",
    "y_coord",
    "lat_dd",
    "latitude_dd",
    "decimallatitude",
];
const WKT_NAMES: &[&str] = &["wkt", "geometry", "geom", "the_geom", "shape"];

pub fn guess_columns(cols: &[String]) -> TabularMapping {
    let find = |names: &[&str]| cols.iter().find(|c| names.contains(&c.to_ascii_lowercase().trim())).cloned();
    TabularMapping {
        columns: cols.to_vec(),
        x_column: find(X_NAMES),
        y_column: find(Y_NAMES),
        wkt_column: find(WKT_NAMES),
    }
}

/// True when the mapped columns are named like geographic longitude/latitude.
pub fn looks_geographic(m: &TabularMapping) -> bool {
    let geo = |c: &Option<String>, names: &[&str]| {
        c.as_ref().is_some_and(|c| names.contains(&c.to_ascii_lowercase().trim()))
    };
    geo(&m.x_column, &["lon", "lng", "long", "longitude", "lon_dd", "longitude_dd", "decimallongitude"])
        && geo(&m.y_column, &["lat", "latitude", "lat_dd", "latitude_dd", "decimallatitude"])
}

/// Parse a coordinate cell: numbers, or text using a decimal comma.
pub fn parse_coord(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let t = s.trim();
            t.parse::<f64>().ok().or_else(|| {
                if t.matches(',').count() == 1 && !t.contains('.') {
                    t.replace(',', ".").parse().ok()
                } else {
                    None
                }
            })
        }
        _ => None,
    }
    .filter(|f| f.is_finite())
}

/// Windows-1252 / ISO-8859-1 → UTF-8 for CSV files that are not valid UTF-8.
pub fn transcode_if_needed(path: &Path, scratch: &Path, issues: &mut Vec<Issue>) -> Result<PathBuf> {
    let bytes = std::fs::read(path)?;
    if std::str::from_utf8(&bytes).is_ok() {
        return Ok(path.to_path_buf());
    }
    const CP1252: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    let s: String = bytes
        .iter()
        .map(|&b| if (0x80..0xA0).contains(&b) { CP1252[(b - 0x80) as usize] } else { b as char })
        .collect();
    std::fs::create_dir_all(scratch)?;
    let out = scratch.join(path.file_name().unwrap_or_default());
    std::fs::write(&out, s)?;
    issues.push(Issue::warning(
        None,
        None,
        "the file is not UTF-8; it was read as Windows-1252 (Western European)",
    ));
    Ok(out)
}

fn probe_layer(ds: &Dataset, path: &str, idx: usize, driver: &str) -> Result<LayerProbe> {
    let mut layer = ds.layer(idx)?;
    let lname = layer.name();
    let (src_names, types) = layer_fields(&layer);
    let names = sanitize_field_names(&src_names);
    let fields: Vec<FieldDef> =
        names.iter().zip(&types).map(|(n, t)| FieldDef { name: n.clone(), ty: *t }).collect();
    let srs = layer.spatial_ref();
    let is_tab = matches!(driver, "CSV" | "XLSX");
    let tabular = is_tab.then(|| guess_columns(&src_names));
    let assumed = |method: &str| CrsInfo {
        epsg: Some(4326),
        name: "WGS 84".into(),
        wkt: String::new(),
        method: method.into(),
        confidence: None,
    };
    // Mirrors the import's rules: lon/lat columns, and GeoParquet without "crs" (OGC:CRS84).
    let crs_info = srs.as_ref().map(crs::identify).or_else(|| match &tabular {
        Some(t) if t.wkt_column.is_none() && looks_geographic(t) => Some(assumed("columns")),
        _ if driver == "Parquet" => Some(assumed("geoparquet")),
        _ => None,
    });
    // GeometryType of the layer (wkbNone for plain tables).
    // SAFETY: valid layer handle.
    let gt = unsafe { gdal_sys::OGR_L_GetGeomType(layer.c_layer()) };
    let geometry_type = if gt == gdal_sys::OGRwkbGeometryType::wkbNone {
        if is_tab { "Point".into() } else { "None".into() }
    } else {
        // SAFETY: returns a static string.
        unsafe { CStr::from_ptr(gdal_sys::OGRGeometryTypeToName(gt)) }.to_string_lossy().into_owned()
    };
    let feature_count = layer.try_feature_count();
    let bbox = match (&srs, layer.try_get_extent().ok().flatten()) {
        (Some(_), Some(e)) => {
            let def = match crs_info.as_ref().and_then(|c| c.epsg) {
                Some(code) => format!("EPSG:{code}"),
                None => crs_info.as_ref().map(|c| c.wkt.clone()).unwrap_or_default(),
            };
            crs::Transformer::new(&def, "EPSG:4326", None)
                .and_then(|t| t.bbox([e.MinX, e.MinY, e.MaxX, e.MaxY]))
                .ok()
        }
        _ => None,
    };
    let mut sample = Vec::new();
    let (mut checked, mut empty, mut invalid) = (0u64, 0u64, 0u64);
    for f in layer.features() {
        if checked >= SCAN_LIMIT {
            break;
        }
        checked += 1;
        match feature_geometry(&f) {
            None if !is_tab => empty += 1,
            Some(g) if g.is_empty() => empty += 1,
            Some(g) if !g.is_valid() => invalid += 1,
            _ => {}
        }
        if sample.len() < SAMPLE_ROWS {
            let mut m = Map::new();
            for (i, n) in names.iter().enumerate() {
                m.insert(n.clone(), feature_field(&f, i, types[i]));
            }
            sample.push(m);
        }
    }
    let encoding = layer.metadata_item("SOURCE_ENCODING", "SHAPEFILE");
    let dest = if ds.layer_count() > 1 { lname.clone() } else { stem_of(path) };
    Ok(LayerProbe {
        key: format!("{path}|{lname}"),
        path: path.to_string(),
        layer: lname,
        driver: driver.to_string(),
        geometry_type,
        feature_count,
        crs: crs_info,
        bbox,
        fields,
        source_fields: src_names,
        sample,
        checked,
        empty_geometries: empty,
        invalid_geometries: invalid,
        tabular,
        destination: dest,
        encoding,
    })
}

fn probe_raster_ds(ds: &Dataset, path: &str) -> Result<RasterProbe> {
    let (w, h) = ds.raster_size();
    let bands = ds.raster_count();
    let b1 = ds.rasterband(1)?;
    let gt = ds.geo_transform().ok();
    let srs = ds.spatial_ref().ok();
    let crs_info = srs.as_ref().map(crs::identify);
    let bbox = match (gt, &crs_info) {
        (Some(g), Some(c)) => {
            let xs = [g[0], g[0] + g[1] * w as f64 + g[2] * h as f64];
            let ys = [g[3], g[3] + g[4] * w as f64 + g[5] * h as f64];
            let ext = [xs[0].min(xs[1]), ys[0].min(ys[1]), xs[0].max(xs[1]), ys[0].max(ys[1])];
            let def = c.epsg.map(|e| format!("EPSG:{e}")).unwrap_or_else(|| c.wkt.clone());
            crs::Transformer::new(&def, "EPSG:4326", None).and_then(|t| t.bbox(ext)).ok()
        }
        _ => None,
    };
    let mut dates = Vec::new();
    for domain in ["", "IMAGERY"] {
        for item in ds.metadata_domain(domain).unwrap_or_default() {
            let up = item.to_ascii_uppercase();
            if up.contains("DATE") || up.contains("TIME") {
                dates.push(item);
            }
        }
    }
    let layout = ds.metadata_item("LAYOUT", "IMAGE_STRUCTURE");
    let driver = ds.driver().short_name();
    Ok(RasterProbe {
        key: format!("{path}|raster"),
        path: path.to_string(),
        driver,
        width: w,
        height: h,
        bands,
        data_type: format!("{:?}", b1.band_type()).replace("GDT_", ""),
        nodata: b1.no_data_value(),
        crs: crs_info,
        bbox,
        resolution: gt.map(|g| [g[1].abs(), g[5].abs()]).unwrap_or([0.0, 0.0]),
        is_cog: layout.as_deref() == Some("COG"),
        overviews: b1.overview_count().unwrap_or(0).max(0) as usize,
        compression: ds.metadata_item("COMPRESSION", "IMAGE_STRUCTURE"),
        dates,
        destination: stem_of(path),
    })
}

/// Probe a local file, archive or directory (or a GDAL `/vsicurl/` path).
pub fn probe(source: &Path, scratch: &Path) -> Result<ProbeReport> {
    let _net = NetworkBlock::new();
    probe_inner(source, scratch)
}

/// Probe without the network block (remote COG/GeoJSON via /vsicurl/ after a verified range check).
pub fn probe_remote(vsi: &str) -> Result<ProbeReport> {
    let mut report =
        ProbeReport { source: vsi.into(), bytes: 0, layers: vec![], rasters: vec![], issues: vec![] };
    probe_path(vsi, &mut report)?;
    Ok(report)
}

fn probe_inner(source: &Path, scratch: &Path) -> Result<ProbeReport> {
    let meta = std::fs::metadata(source).with_context(|| format!("{} not found", source.display()))?;
    let mut report = ProbeReport {
        source: display_name(&source.to_string_lossy()),
        bytes: if meta.is_file() { meta.len() } else { 0 },
        layers: vec![],
        rasters: vec![],
        issues: vec![],
    };
    let mut paths: Vec<String> = Vec::new();
    if meta.is_dir() {
        let mut parquet = false;
        for e in walk(source)? {
            match ext_of(&e.to_string_lossy()).as_str() {
                "parquet" => parquet = true,
                x if DATA_EXTS.contains(&x) => {
                    if x == "shp" && !shapefile_components(&e, &mut report.issues) {
                        continue;
                    }
                    if !matches!(x, "parquet") {
                        paths.push(e.to_string_lossy().into_owned());
                    }
                }
                _ => {}
            }
        }
        if parquet {
            // A directory of (Hive-partitioned) Parquet files is one dataset.
            paths.push(source.to_string_lossy().into_owned());
        }
    } else {
        let x = ext_of(&source.to_string_lossy());
        match x.as_str() {
            "zip" => paths.extend(archive_members(source, &mut report.issues)?),
            "shp" => {
                if shapefile_components(source, &mut report.issues) {
                    paths.push(source.to_string_lossy().into_owned());
                }
            }
            "csv" | "tsv" => {
                let p = transcode_if_needed(source, scratch, &mut report.issues)?;
                paths.push(p.to_string_lossy().into_owned());
            }
            "dbf" | "shx" | "prj" | "cpg" => {
                bail!(
                    "{} is part of a Shapefile; add the .shp together with its .shx, .dbf and .prj files",
                    report.source
                )
            }
            _ => paths.push(source.to_string_lossy().into_owned()),
        }
    }
    if paths.is_empty() && report.issues.iter().all(|i| i.severity != "error") {
        bail!("no supported data was found in {}", report.source);
    }
    for p in paths {
        if let Err(e) = probe_path(&p, &mut report) {
            let (name, m) = (display_name(&p), e.to_string());
            report.issues.push(Issue::error(
                None,
                None,
                if m.starts_with(&name) { m } else { format!("{name}: {m}") },
            ));
        }
    }
    if report.layers.is_empty() && report.rasters.is_empty() {
        let why = report.issues.iter().map(|i| i.message.clone()).collect::<Vec<_>>().join("; ");
        bail!("{} could not be read: {why}", report.source);
    }
    Ok(report)
}

fn probe_path(p: &str, report: &mut ProbeReport) -> Result<()> {
    let x = ext_of(p);
    let raster_ext = matches!(x.as_str(), "tif" | "tiff" | "jp2");
    if raster_ext {
        let ds = open_raster(p)?;
        report.rasters.push(probe_raster_ds(&ds, p)?);
        return Ok(());
    }
    let ds = open_vector(p, if x == "parquet" || Path::new(p).is_dir() { Some("Parquet") } else { None })?;
    let driver = ds.driver().short_name();
    if !VECTOR_DRIVERS.contains(&driver.as_str()) {
        bail!("format {driver} is not supported");
    }
    if ds.layer_count() == 0 {
        bail!("the file has no layers");
    }
    for i in 0..ds.layer_count() {
        match probe_layer(&ds, p, i, &driver) {
            Ok(l) => report.layers.push(l),
            Err(e) => report.issues.push(Issue::error(None, None, format!("layer {i}: {e}"))),
        }
    }
    Ok(())
}

fn walk(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)?.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
            if out.len() > MAX_ARCHIVE_ENTRIES {
                bail!("the folder has more than {MAX_ARCHIVE_ENTRIES} files");
            }
        }
    }
    out.sort();
    Ok(out)
}
