//! Export a dataset to a file. The export is recorded in the dataset's lineage.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    DriverManager,
    spatial_ref::SpatialRef,
    vector::{Feature as OgrFeature, Geometry, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    blobs::{Blobs, sha256_file},
    crs::{self, Transformer, crs_definition},
    model::{DatasetKind, FieldType, LineageStep},
    query::scan,
    store::FeatureStore,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Gpkg,
    Geojson,
    Shapefile,
    Csv,
    Kml,
    Parquet,
    Fgb,
    Xlsx,
    Geotiff,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Gpkg => "gpkg",
            Format::Geojson => "geojson",
            Format::Shapefile => "zip",
            Format::Csv => "csv",
            Format::Kml => "kml",
            Format::Parquet => "parquet",
            Format::Fgb => "fgb",
            Format::Xlsx => "xlsx",
            Format::Geotiff => "tif",
        }
    }
    pub fn mime(self) -> &'static str {
        match self {
            Format::Geojson => "application/geo+json",
            Format::Csv => "text/csv",
            Format::Kml => "application/vnd.google-earth.kml+xml",
            Format::Shapefile => "application/zip",
            Format::Geotiff => "image/tiff",
            _ => "application/octet-stream",
        }
    }
    fn driver(self) -> &'static str {
        match self {
            Format::Gpkg => "GPKG",
            Format::Geojson => "GeoJSON",
            Format::Shapefile => "ESRI Shapefile",
            Format::Csv => "CSV",
            Format::Kml => "KML",
            Format::Parquet => "Parquet",
            Format::Fgb => "FlatGeobuf",
            Format::Xlsx => "XLSX",
            Format::Geotiff => "GTiff",
        }
    }
    /// Formats whose specification fixes the CRS to WGS 84 longitude/latitude.
    fn forced_wgs84(self) -> bool {
        matches!(self, Format::Geojson | Format::Kml)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub path: PathBuf,
    pub file_name: String,
    pub format: Format,
    pub bytes: u64,
    pub sha256: String,
    pub features: u64,
    pub crs: String,
    pub warnings: Vec<String>,
}

fn safe_name(s: &str) -> String {
    let n: String =
        s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let n = n.trim_matches('_').to_string();
    if n.is_empty() { "layer".into() } else { n.chars().take(60).collect() }
}

fn geom_type(name: &str) -> OGRwkbGeometryType::Type {
    match name {
        "Point" => OGRwkbGeometryType::wkbPoint,
        "LineString" => OGRwkbGeometryType::wkbLineString,
        "Polygon" => OGRwkbGeometryType::wkbPolygon,
        "MultiPoint" => OGRwkbGeometryType::wkbMultiPoint,
        "MultiLineString" => OGRwkbGeometryType::wkbMultiLineString,
        "MultiPolygon" => OGRwkbGeometryType::wkbMultiPolygon,
        _ => OGRwkbGeometryType::wkbUnknown,
    }
}

/// Write dataset `id` to `dir/<name>.<ext>` (in `crs` when given, else the dataset CRS).
pub fn export(
    store: &dyn FeatureStore,
    blobs: &Blobs,
    id: &str,
    format: Format,
    dir: &Path,
    crs: Option<&str>,
) -> Result<ExportResult> {
    let rec = store.get(id)?;
    std::fs::create_dir_all(dir)?;
    let base = safe_name(&rec.name);
    let out = match format {
        Format::Shapefile => dir.join(format!("{base}.shp.zip")),
        _ => dir.join(format!("{base}.{}", format.extension())),
    };
    if out.exists() {
        std::fs::remove_file(&out)?;
    }
    let mut warnings = Vec::new();
    if rec.kind == DatasetKind::Raster {
        if format != Format::Geotiff {
            bail!("rasters export as GeoTIFF (cloud optimised)");
        }
        let r = rec.raster.as_ref().ok_or_else(|| anyhow!("raster data missing"))?;
        std::fs::copy(blobs.path(&r.sha256)?, &out).context("raster file is missing from local storage")?;
        let label = crs_definition_label(&rec);
        return finish(store, rec, format, out, 0, label, warnings);
    }
    if format == Format::Geotiff {
        bail!("vector layers cannot be exported as GeoTIFF");
    }
    let target = if format.forced_wgs84() {
        if crs.is_some_and(|c| !c.contains("4326")) {
            warnings.push(format!(
                "{} always uses WGS 84 longitude/latitude; the chosen CRS was ignored",
                format.driver()
            ));
        }
        Some("EPSG:4326".to_string())
    } else {
        crs.map(|c| crs::parse_user_crs(c).map(|i| i.epsg.map(|e| format!("EPSG:{e}")).unwrap_or(i.wkt)))
            .transpose()?
    };
    let t = match &target {
        Some(dst) if *dst != crs_definition(&rec) => {
            Some(Transformer::new(&crs_definition(&rec), dst, rec.bbox)?)
        }
        _ => None,
    };
    let mut srs = match &target {
        Some(d) => Some(SpatialRef::from_definition(d)?),
        None => crate::store::gpkg::spatial_ref(&rec)?,
    };
    if let Some(s) = srs.as_mut() {
        s.set_axis_mapping_strategy(gdal::spatial_ref::AxisMappingStrategy::TraditionalGisOrder);
    }
    let gtype = geom_type(&rec.geometry_type);
    if format == Format::Shapefile && gtype == OGRwkbGeometryType::wkbUnknown {
        bail!(
            "a Shapefile holds a single geometry type, but this layer mixes types; export as GeoPackage or GeoJSON instead"
        );
    }
    // GDAL writes a zipped Shapefile directly when the name ends in .shp.zip.
    let gdal_path = out.to_string_lossy().into_owned();
    let drv = DriverManager::get_driver_by_name(format.driver())?;
    let mut ds =
        drv.create_vector_only(&gdal_path).with_context(|| format!("cannot create {}", out.display()))?;
    let lopts: Vec<&str> = match format {
        Format::Csv => vec!["GEOMETRY=AS_WKT", "CREATE_CSVT=YES"],
        Format::Geojson => vec!["RFC7946=YES", "WRITE_NAME=NO"],
        Format::Shapefile => vec!["ENCODING=UTF-8"],
        _ => vec![],
    };
    let mut features = 0u64;
    {
        let layer = ds.create_layer(LayerOptions {
            name: &base,
            srs: srs.as_ref(),
            ty: gtype,
            options: if lopts.is_empty() { None } else { Some(&lopts) },
        })?;
        let defs: Vec<(&str, OGRFieldType::Type)> = rec
            .fields
            .iter()
            .map(|f| {
                (
                    f.name.as_str(),
                    match f.ty {
                        FieldType::Integer | FieldType::Boolean => OGRFieldType::OFTInteger64,
                        FieldType::Real => OGRFieldType::OFTReal,
                        FieldType::Text => OGRFieldType::OFTString,
                        FieldType::Date => OGRFieldType::OFTDate,
                        FieldType::DateTime => OGRFieldType::OFTDateTime,
                    },
                )
            })
            .collect();
        layer.create_defn_fields(&defs)?;
        // Spreadsheets have no geometry column: write the geometry as WKT text.
        let wkt_idx = if format == Format::Xlsx {
            let name = if rec.field("WKT").is_some() { "geometry_wkt" } else { "WKT" };
            layer.create_defn_fields(&[(name, OGRFieldType::OFTString)])?;
            Some(rec.fields.len())
        } else {
            None
        };
        if format == Format::Shapefile && rec.fields.iter().any(|f| f.name.len() > 10) {
            warnings.push(
                "Shapefile field names are limited to 10 characters; longer names were shortened".into(),
            );
        }
        let defn = layer.defn();
        scan(store, &rec, None, None, |f| {
            let mut of = OgrFeature::new(defn)?;
            if let Some(w) = &f.wkb {
                let w = match &t {
                    Some(t) => t.wkb(w)?,
                    None => w.clone(),
                };
                let g = Geometry::from_wkb(&w)?;
                match wkt_idx {
                    Some(i) => of.set_field_string(i, &g.wkt()?)?,
                    None => of.set_geometry(g)?,
                }
            }
            for (i, fd) in rec.fields.iter().enumerate() {
                match f.props.get(&fd.name).unwrap_or(&Value::Null) {
                    Value::Null => of.set_field_null(i)?,
                    Value::Bool(b) => of.set_field_integer64(i, *b as i64)?,
                    Value::Number(n) if fd.ty == FieldType::Real => {
                        of.set_field_double(i, n.as_f64().unwrap_or(0.0))?
                    }
                    Value::Number(n) => match n.as_i64() {
                        Some(v) => of.set_field_integer64(i, v)?,
                        None => of.set_field_double(i, n.as_f64().unwrap_or(0.0))?,
                    },
                    Value::String(s) => of.set_field_string(i, s)?,
                    other => of.set_field_string(i, &other.to_string())?,
                }
            }
            of.create(&layer)?;
            features += 1;
            Ok(true)
        })?;
    }
    ds.flush_cache()?;
    drop(ds);
    let label = target.clone().unwrap_or_else(|| crs_definition_label(&rec));
    finish(store, rec, format, out, features, label, warnings)
}

fn crs_definition_label(rec: &crate::model::DatasetRecord) -> String {
    rec.epsg.map(|e| format!("EPSG:{e}")).unwrap_or_else(|| rec.crs_name.clone())
}

fn finish(
    store: &dyn FeatureStore,
    mut rec: crate::model::DatasetRecord,
    format: Format,
    out: PathBuf,
    features: u64,
    crs: String,
    warnings: Vec<String>,
) -> Result<ExportResult> {
    let bytes = std::fs::metadata(&out)?.len();
    let sha256 = sha256_file(&out)?;
    let file_name = out.file_name().and_then(|n| n.to_str()).unwrap_or("export").to_string();
    rec.lineage.push(LineageStep::new(
        "export",
        json!({"format": format, "file": file_name, "sha256": sha256, "features": features, "crs": crs, "revision": rec.revision}),
    ));
    store.update_record(&rec)?;
    Ok(ExportResult { path: out, file_name, format, bytes, sha256, features, crs, warnings })
}
