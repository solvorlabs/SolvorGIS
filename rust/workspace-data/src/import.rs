//! Import: complete output first, then registration.
//!
//! Vector layers are read in batches into a staging table with a row-level issue report;
//! the dataset is registered only once every row has been read (a failure drops the staging
//! table). Each file or layer is imported independently, so a bad file never affects others.
//! Rasters become COGs in the content-addressed blob store (NoData, data type and bands kept).

use std::{
    collections::{BTreeSet, HashMap},
    ffi::{CStr, CString, c_char},
    path::Path,
    ptr,
    time::Instant,
};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    Dataset,
    vector::{Geometry, LayerAccess},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    blobs::Blobs,
    crs::{self, CrsInfo},
    expr::coerce,
    model::{
        DatasetKind, DatasetRecord, FieldDef, Issue, LineageStep, NewFeature, RasterInfo, new_id, now,
        sanitize_field_names,
    },
    probe::{self, NetworkBlock, guess_columns, looks_geographic, parse_coord},
    store::FeatureStore,
};

pub const BATCH: usize = 1000;
pub const MAX_ISSUES: usize = 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOptions {
    /// Layer key from the probe (`<path>|<layer>` or `<path>|raster`).
    pub key: String,
    pub name: Option<String>,
    /// CRS to use when the source has none (or to override it): "EPSG:n" or WKT.
    pub crs: Option<String>,
    pub x_column: Option<String>,
    pub y_column: Option<String>,
    pub wkt_column: Option<String>,
    /// Only import features intersecting this [w, s, e, n] box (EPSG:4326).
    pub aoi: Option<[f64; 4]>,
    /// Provenance supplied by the caller (original file name, size, sha256, provider, URL…).
    #[serde(default)]
    pub provenance: Map<String, Value>,
    /// Validity time of the content (e.g. a STAC item's acquisition time). Rasters without it
    /// take a date found in the file name or metadata as a one-day interval.
    #[serde(default)]
    pub time: Option<crate::model::TimeInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub dataset: DatasetRecord,
    pub read: u64,
    pub imported: u64,
    pub skipped: u64,
    pub issues: Vec<Issue>,
    /// Issues beyond `MAX_ISSUES` that were counted but not listed.
    pub more_issues: u64,
    pub seconds: f64,
}

/// The source has no CRS and none was chosen.
#[derive(Debug, thiserror::Error)]
#[error(
    "the coordinate reference system of {0} is unknown; choose one (for example EPSG:28992) and import again"
)]
pub struct NeedsCrs(pub String);

struct Report {
    issues: Vec<Issue>,
    more: u64,
}

impl Report {
    fn push(&mut self, i: Issue) {
        if self.issues.len() < MAX_ISSUES {
            self.issues.push(i);
        } else {
            self.more += 1;
        }
    }
}

/// 2D ISO WKB. Stores hold XY geometries (decision 0015), so Z and M values (KML altitudes,
/// measured lines) are dropped here, on every write path.
pub fn iso_wkb(g: &Geometry) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    iso_wkb_into(g, &mut buf)?;
    Ok(buf)
}

/// Encode the same XY geometry into a reusable buffer.
pub(crate) fn iso_wkb_into(g: &Geometry, buf: &mut Vec<u8>) -> Result<()> {
    // SAFETY: valid handle; the flattened copy is owned; the buffer is sized by OGR_G_WkbSize.
    unsafe {
        let src = g.c_geometry();
        if gdal_sys::OGR_G_Is3D(src) != 0 || gdal_sys::OGR_G_IsMeasured(src) != 0 {
            let flat = crate::geom::geometry_from_owned(gdal_sys::OGR_G_Clone(src));
            gdal_sys::OGR_G_Set3D(flat.c_geometry(), 0);
            gdal_sys::OGR_G_SetMeasured(flat.c_geometry(), 0);
            return iso_wkb_into(&flat, buf);
        }
        let h = src;
        let n = gdal_sys::OGR_G_WkbSize(h) as usize;
        buf.resize(n, 0);
        let err = gdal_sys::OGR_G_ExportToIsoWkb(h, gdal_sys::OGRwkbByteOrder::wkbNDR, buf.as_mut_ptr());
        if err != gdal_sys::OGRErr::OGRERR_NONE {
            bail!("geometry export failed");
        }
        Ok(())
    }
}

/// Linear version of curved geometries (CircularString etc.).
fn linearize(g: &Geometry) -> Result<Vec<u8>> {
    // SAFETY: valid handle; OGR_G_GetLinearGeometry returns an owned geometry.
    unsafe {
        if gdal_sys::OGR_G_HasCurveGeometry(g.c_geometry(), 1) != 0 {
            let h = gdal_sys::OGR_G_GetLinearGeometry(g.c_geometry(), 0.0, ptr::null_mut());
            if h.is_null() {
                bail!("curved geometry could not be linearised");
            }
            let lin = crate::geom::geometry_from_owned(h);
            return iso_wkb(&lin);
        }
    }
    iso_wkb(g)
}

pub(crate) fn base_name(g: &Geometry) -> String {
    let t = crate::geom::base_type(g);
    // SAFETY: returns a static string.
    unsafe { CStr::from_ptr(gdal_sys::OGRGeometryTypeToName(t)) }.to_string_lossy().replace(' ', "")
}

/// The layer geometry type from the set of types seen ("Polygon" + "MultiPolygon" → "MultiPolygon").
pub(crate) fn combine_types(seen: &BTreeSet<String>) -> String {
    if seen.is_empty() {
        return "Geometry".into();
    }
    let core: BTreeSet<String> = seen.iter().map(|t| t.trim_start_matches("Multi").to_string()).collect();
    if core.len() == 1 {
        let c = core.into_iter().next().unwrap_or_default();
        if seen.iter().any(|t| t.starts_with("Multi")) { format!("Multi{c}") } else { c }
    } else {
        "Geometry".into()
    }
}

pub fn new_record(name: &str, kind: DatasetKind, crs: &CrsInfo, fields: Vec<FieldDef>) -> DatasetRecord {
    let ts = now();
    DatasetRecord {
        id: new_id(),
        name: name.to_string(),
        kind,
        geometry_type: "Geometry".into(),
        epsg: crs.epsg,
        crs_wkt: crs.wkt.clone(),
        crs_name: crs.name.clone(),
        fields,
        revision: 1,
        feature_count: 0,
        bbox: None,
        lineage: vec![],
        source: Value::Null,
        raster: None,
        time: None,
        created_at: ts.clone(),
        updated_at: ts,
    }
}

fn split_key(key: &str) -> Result<(&str, &str)> {
    key.rsplit_once('|').ok_or_else(|| anyhow!("invalid layer key"))
}

/// Import one probed layer or raster. Local sources should be read with `network_blocked`.
pub fn import(
    store: &dyn FeatureStore,
    blobs: &Blobs,
    opts: &ImportOptions,
    network_blocked: bool,
) -> Result<ImportResult> {
    let _net = network_blocked.then(NetworkBlock::new);
    let (_, layer) = split_key(&opts.key)?;
    if layer == "raster" { import_raster(store, blobs, opts) } else { import_vector(store, opts) }
}

fn resolve_crs(
    opts: &ImportOptions,
    declared: Option<CrsInfo>,
    what: &str,
) -> Result<(CrsInfo, &'static str)> {
    if let Some(c) = &opts.crs {
        return Ok((crs::parse_user_crs(c)?, "chosen"));
    }
    match declared {
        Some(c) if c.epsg.is_some() || !c.wkt.is_empty() => {
            let m = if c.method == "authority" {
                "declared"
            } else if c.method == "match" {
                "matched"
            } else {
                "definition"
            };
            Ok((c, m))
        }
        _ => Err(NeedsCrs(what.to_string()).into()),
    }
}

fn import_vector(store: &dyn FeatureStore, opts: &ImportOptions) -> Result<ImportResult> {
    let t0 = Instant::now();
    let (path, lname) = split_key(&opts.key)?;
    let is_parquet = Path::new(path).is_dir() || path.to_ascii_lowercase().ends_with(".parquet");
    let ds = probe::open_vector(path, if is_parquet { Some("Parquet") } else { None })?;
    let driver = ds.driver().short_name();
    let mut layer = ds.layer_by_name(lname).map_err(|_| anyhow!("layer {lname} not found"))?;
    let (src_names, types) = probe::layer_fields(&layer);
    let names = sanitize_field_names(&src_names);
    let fields: Vec<FieldDef> =
        names.iter().zip(&types).map(|(n, t)| FieldDef { name: n.clone(), ty: *t }).collect();
    let tabular = matches!(driver.as_str(), "CSV" | "XLSX");
    let mut mapping = guess_columns(&src_names);
    if opts.x_column.is_some() || opts.y_column.is_some() || opts.wkt_column.is_some() {
        mapping.x_column = opts.x_column.clone();
        mapping.y_column = opts.y_column.clone();
        mapping.wkt_column = opts.wkt_column.clone();
    }
    let col = |c: &Option<String>| -> Result<Option<usize>> {
        match c {
            None => Ok(None),
            Some(n) => Ok(Some(
                src_names.iter().position(|s| s == n).ok_or_else(|| anyhow!("column \"{n}\" not found"))?,
            )),
        }
    };
    let (xi, yi, wi) = (col(&mapping.x_column)?, col(&mapping.y_column)?, col(&mapping.wkt_column)?);
    // Tabular sources use the coordinate mapping; GDAL's own CSV geometry detection is ignored.
    let use_mapping = tabular && (wi.is_some() || (xi.is_some() && yi.is_some()));
    let has_layer_geom = !tabular && layer.defn().geom_fields().count() > 0;
    if tabular && !use_mapping {
        bail!(
            "choose the columns that hold the coordinates (x/longitude and y/latitude) or a WKT geometry column"
        );
    }
    let display = probe::display_name(path);
    let declared = layer.spatial_ref().map(|s| crs::identify(&s)).or_else(|| {
        let assumed = |method: &str| CrsInfo {
            epsg: Some(4326),
            name: "WGS 84".into(),
            wkt: String::new(),
            method: method.into(),
            confidence: None,
        };
        if tabular && wi.is_none() && looks_geographic(&mapping) {
            Some(assumed("columns"))
        } else if driver == "Parquet" {
            // GeoParquet: a missing "crs" means OGC:CRS84 (longitude/latitude, WGS 84).
            Some(assumed("geoparquet"))
        } else {
            None
        }
    });
    let (crs_info, crs_method) = resolve_crs(opts, declared, &display)?;
    let crs_method = match (crs_info.method.as_str(), opts.crs.is_none()) {
        ("columns", true) => "assumed from longitude/latitude columns",
        ("geoparquet", true) => "GeoParquet default (OGC:CRS84)",
        _ => crs_method,
    };

    if let Some(aoi) = opts.aoi {
        let def = crs_info.epsg.map(|e| format!("EPSG:{e}")).unwrap_or_else(|| crs_info.wkt.clone());
        let b = crs::Transformer::new("EPSG:4326", &def, Some(aoi))?.bbox(aoi)?;
        layer.set_spatial_filter_rect(b[0], b[1], b[2], b[3]);
    }

    let name = opts.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
        if ds.layer_count() > 1 {
            lname.to_string()
        } else {
            display.split('.').next().unwrap_or("layer").to_string()
        }
    });
    let mut rec = new_record(&name, DatasetKind::Vector, &crs_info, fields.clone());
    store.create_table(&rec)?;
    let result = (|| -> Result<(u64, u64, u64, Report, BTreeSet<String>)> {
        let mut rep = Report { issues: vec![], more: 0 };
        let mut batch: Vec<NewFeature> = Vec::with_capacity(BATCH);
        let (mut read, mut imported, mut skipped) = (0u64, 0u64, 0u64);
        let mut seen_types = BTreeSet::new();
        let id_fields: Vec<usize> =
            names.iter().enumerate().filter(|(_, n)| n.eq_ignore_ascii_case("id")).map(|(i, _)| i).collect();
        let mut id_seen: HashMap<String, u64> = HashMap::new();
        let mut dupes = 0u64;
        for f in layer.features() {
            read += 1;
            let row = Some(read);
            let mut props = Map::new();
            for (i, fd) in fields.iter().enumerate() {
                let v = probe::feature_field(&f, i, fd.ty);
                let v = match coerce(&v, fd.ty) {
                    Ok(v) => v,
                    Err(e) => {
                        rep.push(Issue::warning(row, Some(&fd.name), format!("{e}; stored as empty")));
                        Value::Null
                    }
                };
                if id_fields.contains(&i) && !v.is_null() {
                    let k = v.to_string();
                    if let Some(first) = id_seen.get(&k) {
                        dupes += 1;
                        if dupes <= 20 {
                            rep.push(Issue::warning(
                                row,
                                Some(&fd.name),
                                format!("duplicate value {k} (first seen in row {first})"),
                            ));
                        }
                    } else {
                        id_seen.insert(k, read);
                    }
                }
                props.insert(fd.name.clone(), v);
            }
            let _ = has_layer_geom;
            let wkb = if use_mapping {
                if let Some(wi) = wi {
                    match Some(probe::feature_field(&f, wi, crate::model::FieldType::Text)) {
                        Some(Value::String(w)) if !w.trim().is_empty() => {
                            match Geometry::from_wkt(w.trim()) {
                                Ok(g) => Some(linearize(&g)?),
                                Err(_) => {
                                    rep.push(Issue::error(
                                        row,
                                        Some(&src_names[wi]),
                                        "the geometry text is not valid WKT; row skipped",
                                    ));
                                    skipped += 1;
                                    continue;
                                }
                            }
                        }
                        _ => {
                            rep.push(Issue::error(row, Some(&src_names[wi]), "no geometry; row skipped"));
                            skipped += 1;
                            continue;
                        }
                    }
                } else {
                    let (xi, yi) = (xi.unwrap_or(0), yi.unwrap_or(0));
                    let xv = probe::feature_field(&f, xi, crate::model::FieldType::Text);
                    let yv = probe::feature_field(&f, yi, crate::model::FieldType::Text);
                    match (parse_coord(&xv), parse_coord(&yv)) {
                        (Some(x), Some(y)) => {
                            if crs_info.epsg == Some(4326) && (x.abs() > 180.0 || y.abs() > 90.0) {
                                rep.push(Issue::error(
                                    row,
                                    None,
                                    format!("({x}, {y}) is outside longitude/latitude range; row skipped"),
                                ));
                                skipped += 1;
                                continue;
                            }
                            Some(iso_wkb(&Geometry::from_wkt(&format!("POINT ({x:?} {y:?})"))?)?)
                        }
                        _ => {
                            let bad =
                                if parse_coord(&xv).is_none() { &src_names[xi] } else { &src_names[yi] };
                            rep.push(Issue::error(
                                row,
                                Some(bad),
                                "missing or non-numeric coordinate; row skipped",
                            ));
                            skipped += 1;
                            continue;
                        }
                    }
                }
            } else {
                match probe::feature_geometry(&f) {
                    None => {
                        rep.push(Issue::warning(row, None, "feature has no geometry"));
                        None
                    }
                    Some(g) if g.is_empty() => {
                        rep.push(Issue::warning(row, None, "empty geometry"));
                        None
                    }
                    Some(g) => {
                        if !g.is_valid() {
                            rep.push(Issue::warning(
                                row,
                                None,
                                "invalid geometry (for example self-intersecting); kept, use Repair",
                            ));
                        }
                        Some(linearize(g)?)
                    }
                }
            };
            if let Some(w) = &wkb {
                seen_types.insert(base_name(&Geometry::from_wkb(w)?));
            }
            batch.push(NewFeature { fid: None, wkb, props });
            imported += 1;
            if batch.len() >= BATCH {
                store.insert_staged(&rec, &batch)?;
                batch.clear();
            }
        }
        if !batch.is_empty() {
            store.insert_staged(&rec, &batch)?;
        }
        if dupes > 20 {
            rep.push(Issue::warning(None, None, format!("{dupes} duplicate id values in total")));
        }
        Ok((read, imported, skipped, rep, seen_types))
    })();
    let (read, imported, skipped, rep, seen) = match result {
        Ok(r) => r,
        Err(e) => {
            let _ = store.drop_dataset(&rec.id);
            return Err(e);
        }
    };
    rec.geometry_type = combine_types(&seen);
    let mut detail = json!({
        "driver": driver,
        "source": display,
        "layer": lname,
        "crs": crs_info.epsg.map(|e| format!("EPSG:{e}")).unwrap_or_else(|| crs_info.name.clone()),
        "crsMethod": crs_method,
        "featuresRead": read,
        "featuresImported": imported,
        "rowsSkipped": skipped,
    });
    if let Some(aoi) = opts.aoi {
        detail["aoi"] = json!(aoi);
    }
    if tabular {
        detail["mapping"] = json!({"x": mapping.x_column, "y": mapping.y_column, "wkt": mapping.wkt_column});
    }
    for (k, v) in &opts.provenance {
        detail[k] = v.clone();
    }
    rec.lineage.push(LineageStep::new("ingest", detail));
    if let Err(e) = store.register(&rec) {
        let _ = store.drop_dataset(&rec.id);
        return Err(e);
    }
    let dataset = store.get(&rec.id)?;
    Ok(ImportResult {
        dataset,
        read,
        imported,
        skipped,
        issues: rep.issues,
        more_issues: rep.more,
        seconds: t0.elapsed().as_secs_f64(),
    })
}

// ------------------------------------------------------------------ rasters

/// Run GDALTranslate with command-line style arguments.
pub fn translate(src: &Dataset, dst: &Path, args: &[&str]) -> Result<()> {
    let cargs: Vec<CString> = args.iter().map(|a| CString::new(*a)).collect::<std::result::Result<_, _>>()?;
    let mut ptrs: Vec<*mut c_char> = cargs.iter().map(|a| a.as_ptr() as *mut c_char).collect();
    ptrs.push(ptr::null_mut());
    let d = CString::new(dst.to_string_lossy().as_ref())?;
    // SAFETY: argv is NULL-terminated and outlives the options object; handles are released.
    unsafe {
        let o = gdal_sys::GDALTranslateOptionsNew(ptrs.as_mut_ptr(), ptr::null_mut());
        if o.is_null() {
            bail!("invalid translate options");
        }
        let mut usage = 0;
        let out = gdal_sys::GDALTranslate(d.as_ptr(), src.c_dataset(), o, &mut usage);
        gdal_sys::GDALTranslateOptionsFree(o);
        if out.is_null() {
            bail!("raster conversion failed: {}", last_error());
        }
        gdal_sys::GDALClose(out);
    }
    Ok(())
}

pub fn last_error() -> String {
    // SAFETY: thread-local, NUL-terminated buffer.
    unsafe {
        let p = gdal_sys::CPLGetLastErrorMsg();
        if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
    }
}

/// Band descriptions, [scale, offset] and [2nd, 98th] percentiles (from a decimated read of at
/// most 1024 × 1024 pixels, NoData excluded).
/// Band names, [scale, offset] and [2 %, 98 %] percentiles per band.
pub type BandMeta = (Vec<String>, Vec<[f64; 2]>, Vec<[f64; 2]>);

pub fn band_meta(path: &Path) -> Result<BandMeta> {
    let ds = Dataset::open(path)?;
    let (w, h) = ds.raster_size();
    let f = (w.max(h) as f64 / 1024.0).max(1.0);
    let (bw, bh) = (((w as f64 / f) as usize).max(1), ((h as f64 / f) as usize).max(1));
    let (mut names, mut so, mut pct) = (vec![], vec![], vec![]);
    for i in 1..=ds.raster_count() {
        let b = ds.rasterband(i)?;
        names.push(gdal::Metadata::description(&b).unwrap_or_default());
        so.push([b.scale().unwrap_or(1.0), b.offset().unwrap_or(0.0)]);
        let nd = b.no_data_value();
        let buf = b.read_as::<f64>((0, 0), (w, h), (bw, bh), None)?;
        let mut v: Vec<f64> =
            buf.data().iter().copied().filter(|x| x.is_finite() && nd.is_none_or(|n| *x != n)).collect();
        if v.is_empty() {
            pct.push([0.0, 0.0]);
            continue;
        }
        v.sort_by(f64::total_cmp);
        let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
        pct.push([at(0.02), at(0.98)]);
    }
    Ok((names, so, pct))
}

pub fn band_stats(path: &Path) -> Result<Vec<[f64; 2]>> {
    let ds = Dataset::open(path)?;
    let mut out = Vec::new();
    for i in 1..=ds.raster_count() {
        let b = ds.rasterband(i)?;
        let (mut min, mut max, mut mean, mut sd) = (0.0, 0.0, 0.0, 0.0);
        // SAFETY: valid band handle; approximate statistics are fine for display stretching.
        let err = unsafe {
            gdal_sys::GDALComputeRasterStatistics(
                b.c_rasterband(),
                1,
                &mut min,
                &mut max,
                &mut mean,
                &mut sd,
                None,
                ptr::null_mut(),
            )
        };
        out.push(if err == gdal_sys::CPLErr::CE_None { [min, max] } else { [0.0, 255.0] });
    }
    Ok(out)
}

fn import_raster(store: &dyn FeatureStore, blobs: &Blobs, opts: &ImportOptions) -> Result<ImportResult> {
    let t0 = Instant::now();
    let (path, _) = split_key(&opts.key)?;
    let display = probe::display_name(path);
    let ds = probe::open_raster(path)?;
    let probe = probe::probe_remote(path).ok().and_then(|p| p.rasters.into_iter().next());
    let declared = ds.spatial_ref().ok().map(|s| crs::identify(&s));
    let (crs_info, crs_method) = resolve_crs(opts, declared.clone(), &display)?;
    let tmp = blobs.tmp_path("import.tif")?;
    let local_cog = probe.as_ref().is_some_and(|p| p.is_cog)
        && !path.starts_with("/vsi")
        && opts.crs.is_none()
        && opts.aoi.is_none();
    let mut args: Vec<String> = vec![];
    if local_cog {
        std::fs::copy(path, &tmp).context("copy COG")?;
    } else {
        args.extend(
            [
                "-of",
                "COG",
                "-co",
                "COMPRESS=DEFLATE",
                "-co",
                "BIGTIFF=IF_SAFER",
                "-co",
                "OVERVIEWS=IGNORE_EXISTING",
            ]
            .map(String::from),
        );
        if declared.as_ref().is_none_or(|d| d.epsg.is_none() && d.wkt.is_empty()) || opts.crs.is_some() {
            args.push("-a_srs".into());
            args.push(crs_info.epsg.map(|e| format!("EPSG:{e}")).unwrap_or_else(|| crs_info.wkt.clone()));
        }
        if let Some(aoi) = opts.aoi {
            let def = crs_info.epsg.map(|e| format!("EPSG:{e}")).unwrap_or_else(|| crs_info.wkt.clone());
            let b = crs::Transformer::new("EPSG:4326", &def, Some(aoi))?.bbox(aoi)?;
            // The window on the source's own pixel grid, cut to the raster (never padded and
            // never shifted by a fraction of a pixel, so clipped scenes stay aligned).
            let gt = ds.geo_transform()?;
            let (w, h) = ds.raster_size();
            let cx = |x: f64| (x - gt[0]) / gt[1];
            let cy = |y: f64| (y - gt[3]) / gt[5];
            let (c0, c1) =
                (cx(b[0]).min(cx(b[2])).floor().max(0.0), cx(b[0]).max(cx(b[2])).ceil().min(w as f64));
            let (r0, r1) =
                (cy(b[1]).min(cy(b[3])).floor().max(0.0), cy(b[1]).max(cy(b[3])).ceil().min(h as f64));
            if c1 <= c0 || r1 <= r0 {
                bail!("the chosen area does not overlap {display}");
            }
            args.extend([
                "-srcwin".into(),
                (c0 as i64).to_string(),
                (r0 as i64).to_string(),
                ((c1 - c0) as i64).to_string(),
                ((r1 - r0) as i64).to_string(),
            ]);
        }
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        translate(&ds, &tmp, &a)?;
    }
    drop(ds);
    let stats = band_stats(&tmp).unwrap_or_default();
    let (band_names, scale_offset, percentiles) = band_meta(&tmp).unwrap_or_default();
    let (sha, bytes, stored) = blobs.put_file(&tmp)?;
    let out = probe::open_raster(&stored.to_string_lossy())?;
    let (w, h) = out.raster_size();
    let gt = out.geo_transform()?;
    let b1 = out.rasterband(1)?;
    let ext = {
        let xs = [gt[0], gt[0] + gt[1] * w as f64];
        let ys = [gt[3], gt[3] + gt[5] * h as f64];
        [xs[0].min(xs[1]), ys[0].min(ys[1]), xs[0].max(xs[1]), ys[0].max(ys[1])]
    };
    let raster = RasterInfo {
        sha256: sha.clone(),
        bytes,
        width: w,
        height: h,
        bands: out.raster_count(),
        data_type: format!("{:?}", b1.band_type()).replace("GDT_", ""),
        nodata: b1.no_data_value(),
        resolution: [gt[1].abs(), gt[5].abs()],
        stats,
        band_names,
        scale_offset,
        percentiles,
        unit: out.rasterband(1).ok().and_then(|b| {
            let u = b.unit();
            (!u.is_empty()).then_some(u)
        }),
    };
    let name = opts
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| display.split('.').next().unwrap_or("raster").to_string());
    let mut rec = new_record(&name, DatasetKind::Raster, &crs_info, vec![]);
    rec.geometry_type = "None".into();
    rec.bbox = crs::bbox_to_wgs84(&rec, ext).ok();
    rec.raster = Some(raster);
    rec.time = opts.time.clone().or_else(|| {
        // Only acquisition or sensing times count; TIFFTAG_DATETIME and similar keys are when
        // the file was written, not when the scene was taken.
        let from_meta = probe.as_ref().and_then(|p| {
            p.dates.iter().find_map(|d| {
                let (k, v) = d.split_once('=')?;
                let k = k.to_ascii_uppercase();
                let acquisition =
                    ["ACQUI", "SENSING", "DATE_ACQUIRED", "DATATAKE", "START_TIME", "OBSERVATION"]
                        .iter()
                        .any(|w| k.contains(w));
                if acquisition { crate::time::normalize(v).ok() } else { None }
            })
        });
        match from_meta {
            Some(t) => Some(crate::model::TimeInfo {
                start: Some(t),
                product: "imagery".into(),
                label: Some("time from the file metadata".into()),
                ..Default::default()
            }),
            None => crate::time::date_from_name(&display).map(|i| crate::model::TimeInfo {
                start: Some(i.start),
                end: Some(i.end),
                product: "imagery".into(),
                label: Some("date from the file name (time of day unknown)".into()),
                ..Default::default()
            }),
        }
    });
    let mut detail = json!({
        "driver": probe.as_ref().map(|p| p.driver.clone()).unwrap_or_default(),
        "source": display,
        "crs": crs_info.epsg.map(|e| format!("EPSG:{e}")).unwrap_or_else(|| crs_info.name.clone()),
        "crsMethod": crs_method,
        "convertedTo": if local_cog { "COG (copied unchanged)" } else { "COG (DEFLATE)" },
        "sha256": sha,
        "dates": probe.as_ref().map(|p| p.dates.clone()).unwrap_or_default(),
    });
    if let Some(aoi) = opts.aoi {
        detail["aoi"] = json!(aoi);
    }
    for (k, v) in &opts.provenance {
        detail[k] = v.clone();
    }
    rec.lineage.push(LineageStep::new("ingest", detail));
    store.register(&rec)?;
    Ok(ImportResult {
        dataset: store.get(&rec.id)?,
        read: 1,
        imported: 1,
        skipped: 0,
        issues: vec![],
        more_issues: 0,
        seconds: t0.elapsed().as_secs_f64(),
    })
}
