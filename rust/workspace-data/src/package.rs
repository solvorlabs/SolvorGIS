//! Offline map packages (OUT-05): planning with exact tile sizes, building, resumable verified
//! download, install into the shared blob store (deduplicated across projects), a single-file
//! container for moving packages between machines, verification/repair and storage controls.
//!
//! A package is a regional subset of a data set (catalog + files) plus the project document and
//! the project's own layers. Every file is content-addressed (sha256) and verified on install;
//! the package catalog is unsigned and trusted through those digests.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::{CString, c_char},
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use solvor_gis_engine::dataset::DataSet;

use crate::{
    blobs::{Blobs, sha256_file},
    export::{self, Format},
    import,
    model::{DatasetRecord, now},
    net::{self, NetPolicy},
    pmtiles,
    store::FeatureStore,
};

pub const MAX_PACKAGE_TILES: u64 = 250_000;
/// File extension of a package file ("Solvor GIS package"). Files saved by earlier builds as
/// `.solvorpack` have the same content and still import (the check is the magic, not the name).
pub const PACKAGE_EXT: &str = "sgispack";
/// The container magic is unchanged so earlier package files keep working.
const CONTAINER_MAGIC: &[u8; 8] = b"SOLVORPK";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageRequest {
    pub name: String,
    /// [w, s, e, n] in EPSG:4326.
    pub bbox: [f64; 4],
    pub min_zoom: u8,
    pub max_zoom: u8,
    /// Project document to carry (its data set reference is rewritten to the package).
    #[serde(default)]
    pub project: Value,
    /// User dataset ids to include.
    #[serde(default)]
    pub user_layers: Vec<String>,
    #[serde(default = "yes")]
    pub include_imagery: bool,
    /// Whole-region products: the place-search index, the routing graph and the population rasters.
    /// They cover the whole region and are copied whole (not cut to the area).
    #[serde(default = "yes")]
    pub include_search: bool,
    #[serde(default = "yes")]
    pub include_routing: bool,
    #[serde(default = "yes")]
    pub include_population: bool,
    /// The on-screen online basemap, downloaded for the package area when the package is built
    /// (with the provider's limits) and carried as an offline area of the packaged project.
    #[serde(default)]
    pub basemap: Option<PackageBasemap>,
}

/// What to download of an online basemap (as for an offline area, without the area itself).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageBasemap {
    /// street, satellite or terrain.
    pub kind: String,
    pub provider: String,
    pub name: String,
    pub maxzoom: u8,
    #[serde(default)]
    pub style_url: Option<String>,
    #[serde(default)]
    pub tiles: Option<Vec<String>>,
    #[serde(default)]
    pub dem: Option<crate::basemaps::DemTiles>,
    pub limits: crate::basemaps::DownloadLimits,
}

/// Role of package entries that are files of a downloaded basemap area
/// (`basemaps/<fileId>/<file>`), restored into the project's basemap folder on install.
pub const BASEMAP_ROLE: &str = "basemap";

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EstimateEntry {
    pub path: String,
    pub role: String,
    pub bytes: u64,
    /// True when the size is known exactly (tiles, copied files); false for clipped estimates.
    pub exact: bool,
    pub tiles: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub entries: Vec<EstimateEntry>,
    pub total_bytes: u64,
    pub tiles: u64,
    pub coverage: Coverage,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub bbox: [f64; 4],
    pub min_zoom: u8,
    pub max_zoom: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UserLayer {
    pub path: String,
    pub record: DatasetRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub coverage: Coverage,
    /// The package's own data set id/version, and the data set it was cut from.
    pub data_set: Value,
    pub project: Value,
    pub entries: Vec<ManifestEntry>,
    #[serde(default)]
    pub user_layers: Vec<UserLayer>,
    pub attribution: Vec<String>,
    pub total_bytes: u64,
}

impl Manifest {
    pub fn entry(&self, path: &str) -> Option<&ManifestEntry> {
        self.entries.iter().find(|e| e.path == path)
    }
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            bail!("package format {} is not supported", self.schema_version);
        }
        for e in &self.entries {
            if !crate::blobs::valid_digest(&e.sha256) {
                bail!("package entry {} has an invalid digest", e.path);
            }
            if e.path.starts_with('/') || e.path.contains("..") || e.path.contains('\\') {
                bail!("package entry {} has an unsafe path", e.path);
            }
        }
        if self.entry("catalog.json").is_none() {
            bail!("package has no catalog");
        }
        Ok(())
    }
}

fn check_request(r: &PackageRequest) -> Result<()> {
    let b = r.bbox;
    if !(b[0] < b[2] && b[1] < b[3] && b[0] >= -180.0 && b[2] <= 180.0 && b[1] >= -85.06 && b[3] <= 85.06) {
        bail!("choose a valid area (west < east, south < north)");
    }
    if r.min_zoom > r.max_zoom || r.max_zoom > 18 {
        bail!("zoom range must be within 0–18 with minimum ≤ maximum");
    }
    if r.name.trim().is_empty() {
        bail!("give the package a name");
    }
    Ok(())
}

fn src_zooms(src: &Value, r: &PackageRequest) -> Option<(u8, u8)> {
    let smin = src["minzoom"].as_u64().unwrap_or(0) as u8;
    let smax = src["maxzoom"].as_u64().unwrap_or(14) as u8;
    // Overview sources cover small scales: include all their zooms (clipped to the area), so the
    // basemap still draws when zoomed out below the package's range.
    let (lo, hi) = if smax <= 8 { (smin, smax) } else { (r.min_zoom.max(smin), r.max_zoom.min(smax)) };
    (lo <= hi).then_some((lo, hi))
}

fn wanted_sources(ds: &DataSet, r: &PackageRequest) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    if let Some(m) = ds.catalog["sources"].as_object() {
        for (k, v) in m {
            if !r.include_imagery && v["type"] == "raster" && k != "hillshade" {
                continue;
            }
            out.push((k.clone(), v.clone()));
        }
    }
    out
}

fn feature_stores(ds: &DataSet) -> Vec<(String, Vec<String>)> {
    let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for d in ds.catalog["datasets"].as_array().into_iter().flatten() {
        if let (Some(p), Some(l)) = (d["features"]["path"].as_str(), d["features"]["layer"].as_str()) {
            m.entry(p.to_string()).or_default().push(l.to_string());
        }
    }
    m.into_iter().collect()
}

fn intersects(a: [f64; 4], b: &Value) -> bool {
    let b: Vec<f64> = b.as_array().map(|v| v.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
    b.len() == 4 && a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

/// Whole-region product files to carry: (catalog path, role). Only products whose coverage
/// meets the area are included (one region today; per-region selection when there are more).
fn location_files(ds: &DataSet, r: &PackageRequest) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    let products = &ds.catalog["products"];
    if r.include_search
        && let Some(p) = products.get("search")
        && intersects(r.bbox, &p["coverage"]["bbox"])
        && let Some(path) = p["path"].as_str()
    {
        out.push((path.to_string(), "search"));
    }
    if r.include_routing
        && let Some(p) = products.get("routing")
        && intersects(r.bbox, &p["coverage"]["bbox"])
    {
        for k in ["path", "config"] {
            if let Some(path) = p[k].as_str() {
                out.push((path.to_string(), "routing"));
            }
        }
    }
    if r.include_population {
        for d in ds.catalog["datasets"].as_array().into_iter().flatten().filter(|d| d["kind"] == "population")
        {
            if !intersects(r.bbox, &d["bounds"]) {
                continue;
            }
            for y in d["population"]["years"].as_array().into_iter().flatten() {
                for f in y["fields"].as_array().into_iter().flatten() {
                    if let Some(path) = f["path"].as_str() {
                        out.push((path.to_string(), "population"));
                    }
                }
            }
        }
    }
    out
}

fn elevation_path(ds: &DataSet) -> Option<String> {
    ds.catalog["datasets"].as_array()?.iter().find(|d| d["kind"] == "elevation")?["raster"]["path"]
        .as_str()
        .map(str::to_string)
}

fn static_paths(ds: &DataSet) -> Vec<String> {
    ds.paths().into_iter().filter(|p| p.starts_with("glyphs/") || p.starts_with("sprites/")).collect()
}

/// Exact for tiles and copied files; features and elevation are estimated from their share of
/// the source extent.
pub fn estimate(ds: &DataSet, store: Option<&dyn FeatureStore>, r: &PackageRequest) -> Result<Estimate> {
    check_request(r)?;
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    let mut tiles = 0;
    let region = ds.catalog["region"]["bbox"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_f64).collect::<Vec<_>>())
        .unwrap_or_default();
    let frac = if region.len() == 4 {
        let ix = (r.bbox[2].min(region[2]) - r.bbox[0].max(region[0])).max(0.0);
        let iy = (r.bbox[3].min(region[3]) - r.bbox[1].max(region[1])).max(0.0);
        (ix * iy) / ((region[2] - region[0]) * (region[3] - region[1])).max(1e-12)
    } else {
        1.0
    };
    if frac <= 0.0 {
        bail!(
            "the area is outside the data set coverage ({})",
            ds.catalog["region"]["name"].as_str().unwrap_or("region")
        );
    }
    for (name, src) in wanted_sources(ds, r) {
        let Some((lo, hi)) = src_zooms(&src, r) else { continue };
        let rel = src["path"].as_str().unwrap_or_default();
        let (path, ..) = ds.file(rel).ok_or_else(|| anyhow!("source {name} missing"))?;
        let mut rd = pmtiles::Reader::open(&path)?;
        let (p, _) = pmtiles::plan(&mut rd, r.bbox, lo, hi, MAX_PACKAGE_TILES)?;
        if p.tiles == 0 {
            warnings.push(format!("{name}: no tiles in this area"));
            continue;
        }
        tiles += p.tiles;
        entries.push(EstimateEntry {
            path: rel.into(),
            role: format!("tiles:{name}"),
            bytes: p.bytes + 16_384,
            exact: true,
            tiles: Some(p.tiles),
        });
    }
    for (rel, layers) in feature_stores(ds) {
        if let Some((path, len, _)) = ds.file(&rel) {
            // Share of features inside the area (R-tree counts), applied to the file size.
            let share = feature_share(&path, &layers, r.bbox).unwrap_or(frac);
            let len = feature_store_size(&path, &rel, len);
            entries.push(EstimateEntry {
                path: package_feature_path(ds, &rel).into(),
                role: "features".into(),
                bytes: ((len as f64) * share) as u64 + 98_304,
                exact: false,
                tiles: None,
            });
        }
    }
    if let Some(rel) = elevation_path(ds)
        && let Some((_, len, _)) = ds.file(&rel)
    {
        entries.push(EstimateEntry {
            path: rel,
            role: "elevation".into(),
            bytes: ((len as f64) * frac) as u64 + 4096,
            exact: false,
            tiles: None,
        });
    }
    for rel in static_paths(ds) {
        if let Some((_, len, _)) = ds.file(&rel) {
            entries.push(EstimateEntry {
                path: rel,
                role: "style".into(),
                bytes: len,
                exact: true,
                tiles: None,
            });
        }
    }
    let loc = location_files(ds, r);
    for (rel, role) in &loc {
        if let Some((_, len, _)) = ds.file(rel) {
            entries.push(EstimateEntry {
                path: rel.clone(),
                role: (*role).into(),
                bytes: len,
                exact: true,
                tiles: None,
            });
        }
    }
    if loc.iter().any(|(_, r)| *r != "population") {
        warnings.push(format!(
            "The search index and routing graph cover the whole region ({}) and are copied whole, not cut to the area.",
            ds.catalog["region"]["name"].as_str().unwrap_or("region")
        ));
    }
    if let Some(st) = store {
        for id in &r.user_layers {
            let rec = st.get(id)?;
            let bytes =
                rec.raster.as_ref().map(|x| x.bytes).unwrap_or(rec.feature_count as u64 * 600 + 98_304);
            entries.push(EstimateEntry {
                path: format!("layers/{id}"),
                role: "user-layer".into(),
                bytes,
                exact: rec.raster.is_some(),
                tiles: None,
            });
        }
    }
    let total_bytes = entries.iter().map(|e| e.bytes).sum();
    Ok(Estimate {
        entries,
        total_bytes,
        tiles,
        coverage: Coverage { bbox: r.bbox, min_zoom: r.min_zoom, max_zoom: r.max_zoom },
        warnings,
    })
}

fn plain_feature_path(path: &str) -> Option<&str> {
    path.strip_suffix(".zip").filter(|name| name.ends_with(".gpkg"))
}

fn package_feature_path<'a>(ds: &DataSet, path: &'a str) -> &'a str {
    plain_feature_path(path).filter(|plain| ds.file(plain).is_none()).unwrap_or(path)
}

fn feature_store_size(path: &Path, relative_path: &str, disk_bytes: u64) -> u64 {
    // Package subsets are written as plain GeoPackages. Estimate their size using the original
    // database length when the source is a seek-optimized ZIP.
    let Some(member) = plain_feature_path(relative_path) else { return disk_bytes };
    let member = member.rsplit('/').next().unwrap_or(member);
    let Ok(file) = fs::File::open(path) else { return disk_bytes };
    let Ok(mut archive) = zip::ZipArchive::new(file) else { return disk_bytes };
    archive.by_name(member).map_or(disk_bytes, |file| file.size())
}

fn feature_share(path: &Path, layers: &[String], b: [f64; 4]) -> Result<f64> {
    use gdal::vector::LayerAccess;
    let ds = gdal::Dataset::open(path)?;
    let (mut inside, mut total) = (0u64, 0u64);
    for name in layers {
        let mut l = ds.layer_by_name(name)?;
        total += l.feature_count();
        l.set_spatial_filter_rect(b[0], b[1], b[2], b[3]);
        inside += l.feature_count();
    }
    Ok(if total == 0 { 0.0 } else { inside as f64 / total as f64 })
}

fn vector_translate(src: &Path, dst: &Path, args: &[&str]) -> Result<()> {
    // A fixed timestamp makes identical cuts byte-identical, so packages of the same area share
    // their files in the blob store.
    let _ = gdal::config::set_thread_local_config_option("OGR_CURRENT_DATE", "2000-01-01T00:00:00.000Z");
    let ds = gdal::Dataset::open(src)?;
    let cargs: Vec<CString> = args.iter().map(|a| CString::new(*a)).collect::<std::result::Result<_, _>>()?;
    let mut ptrs: Vec<*mut c_char> = cargs.iter().map(|a| a.as_ptr() as *mut c_char).collect();
    ptrs.push(ptr::null_mut());
    let d = CString::new(dst.to_string_lossy().as_ref())?;
    // SAFETY: argv is NULL-terminated and outlives the options; handles are released.
    unsafe {
        let o = gdal_sys::GDALVectorTranslateOptionsNew(ptrs.as_mut_ptr(), ptr::null_mut());
        if o.is_null() {
            bail!("invalid vector translate options");
        }
        let mut srcs = [ds.c_dataset()];
        let mut usage = 0;
        let out =
            gdal_sys::GDALVectorTranslate(d.as_ptr(), ptr::null_mut(), 1, srcs.as_mut_ptr(), o, &mut usage);
        gdal_sys::GDALVectorTranslateOptionsFree(o);
        if out.is_null() {
            bail!("feature subset failed: {}", import::last_error());
        }
        gdal_sys::GDALClose(out);
    }
    Ok(())
}

fn omit_geopackage_envelope(mut geometry: Vec<u8>) -> Vec<u8> {
    let Some([b'G', b'P', 0, flags]) = geometry.get(..4) else { return geometry };
    // Compact standard, nonempty geometries. Byte order and the WKB payload are preserved.
    if flags & 0xf0 != 0 {
        return geometry;
    }
    let envelope_bytes = match (flags >> 1) & 7 {
        1 => 32,
        2 | 3 => 48,
        4 => 64,
        _ => return geometry,
    };
    let payload_start = 8 + envelope_bytes;
    if geometry.len() > payload_start {
        geometry[3] &= !0b1110;
        geometry.drain(8..payload_start);
    }
    geometry
}

fn compact_feature_store(path: &Path) -> Result<()> {
    use rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER;
    use rusqlite::functions::FunctionFlags;
    use rusqlite::{Connection, OpenFlags};

    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.create_scalar_function("solvor_without_envelope", 1, FunctionFlags::SQLITE_DETERMINISTIC, |ctx| {
        Ok(ctx.get::<Option<Vec<u8>>>(0)?.map(omit_geopackage_envelope))
    })?;
    // GDAL has already populated the R-trees. Only this connection skips their update triggers
    // while removing optional copies of bounds from the geometry headers.
    db.set_db_config(SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
    let tx = db.transaction()?;
    let layers = tx
        .prepare("SELECT table_name, column_name FROM gpkg_geometry_columns ORDER BY table_name")?
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    for (table, column) in layers {
        let table = quote(&table);
        let column = quote(&column);
        tx.execute(&format!("UPDATE {table} SET {column} = solvor_without_envelope({column})"), [])?;
    }
    tx.commit()?;
    db.execute_batch("VACUUM")?;
    Ok(())
}

/// Build a package into `out` (a blob store). Returns the manifest.
pub fn build(
    ds: &DataSet,
    store: Option<&dyn FeatureStore>,
    user_blobs: Option<&Blobs>,
    out: &Blobs,
    r: &PackageRequest,
) -> Result<Manifest> {
    build_package(ds, store, user_blobs, out, r, None, true)
}

/// Build a package; `net` allows downloading the requested online basemap for the area.
pub fn build_with(
    ds: &DataSet,
    store: Option<&dyn FeatureStore>,
    user_blobs: Option<&Blobs>,
    out: &Blobs,
    r: &PackageRequest,
    net: Option<&NetPolicy>,
) -> Result<Manifest> {
    build_package(ds, store, user_blobs, out, r, net, false)
}

fn build_package(
    ds: &DataSet,
    store: Option<&dyn FeatureStore>,
    user_blobs: Option<&Blobs>,
    out: &Blobs,
    r: &PackageRequest,
    net: Option<&NetPolicy>,
    compact_features: bool,
) -> Result<Manifest> {
    check_request(r)?;
    let id = crate::model::new_id();
    let work = out.tmp_dir()?.join(format!("build-{id}"));
    fs::create_dir_all(&work)?;
    let res = build_inner(ds, store, user_blobs, out, r, &id, &work, net, compact_features);
    let _ = fs::remove_dir_all(&work);
    res
}

/// Files under a folder, as (path relative to it with `/`, full path).
fn files_under(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d)? {
            let p = e?.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(rel) = p.strip_prefix(dir) {
                out.push((rel.to_string_lossy().replace('\\', "/"), p.clone()));
            }
        }
    }
    out.sort();
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn build_inner(
    ds: &DataSet,
    store: Option<&dyn FeatureStore>,
    user_blobs: Option<&Blobs>,
    out: &Blobs,
    r: &PackageRequest,
    id: &str,
    work: &Path,
    net: Option<&NetPolicy>,
    compact_features: bool,
) -> Result<Manifest> {
    let mut entries: Vec<ManifestEntry> = Vec::new();
    let put = |path: &str, file: &Path, role: &str, entries: &mut Vec<ManifestEntry>| -> Result<()> {
        let (sha, bytes, _) = out.put_file(file)?;
        entries.push(ManifestEntry { path: path.to_string(), sha256: sha, bytes, role: role.to_string() });
        Ok(())
    };
    let mut catalog = ds.catalog.clone();
    if let Some(o) = catalog.as_object_mut() {
        o.remove("signature");
    }
    let mut kept_sources = serde_json::Map::new();
    for (name, src) in wanted_sources(ds, r) {
        let Some((lo, hi)) = src_zooms(&src, r) else { continue };
        let rel = src["path"].as_str().unwrap_or_default().to_string();
        let (path, ..) = ds.file(&rel).ok_or_else(|| anyhow!("source {name} missing"))?;
        let mut rd = pmtiles::Reader::open(&path)?;
        let tmp = work.join(format!("{name}.pmtiles"));
        match pmtiles::extract(&mut rd, r.bbox, lo, hi, &tmp, MAX_PACKAGE_TILES) {
            Ok(_) => {
                put(&rel, &tmp, &format!("tiles:{name}"), &mut entries)?;
                let mut s = src.clone();
                s["minzoom"] = json!(lo);
                s["maxzoom"] = json!(hi);
                kept_sources.insert(name, s);
            }
            Err(e) if format!("{e}").contains("no tiles") => continue,
            Err(e) => return Err(e),
        }
    }
    let spat = [r.bbox[0].to_string(), r.bbox[1].to_string(), r.bbox[2].to_string(), r.bbox[3].to_string()];
    for (rel, layers) in feature_stores(ds) {
        let (path, ..) = ds.file(&rel).ok_or_else(|| anyhow!("feature store {rel} missing"))?;
        let tmp = work.join("features.gpkg");
        let _ = fs::remove_file(&tmp);
        let mut args: Vec<&str> = vec![
            "-f",
            "GPKG",
            "-preserve_fid",
            "-spat",
            &spat[0],
            &spat[1],
            &spat[2],
            &spat[3],
            "-spat_srs",
            "EPSG:4326",
        ];
        args.extend(layers.iter().map(String::as_str));
        vector_translate(&path, &tmp, &args)?;
        if compact_features {
            compact_feature_store(&tmp)?;
        }
        let plain = package_feature_path(ds, &rel);
        put(plain, &tmp, "features", &mut entries)?;
        if plain != rel {
            if let Some(datasets) = catalog["datasets"].as_array_mut() {
                for dataset in datasets.iter_mut().filter(|item| item["features"]["path"] == rel) {
                    dataset["features"]["path"] = json!(plain);
                }
            }
            if let Some(files) = catalog.pointer_mut("/products/tiles/files").and_then(Value::as_array_mut) {
                for file in files.iter_mut().filter(|item| **item == rel) {
                    *file = json!(plain);
                }
            }
        }
    }
    if let Some(rel) = elevation_path(ds) {
        let (path, ..) = ds.file(&rel).ok_or_else(|| anyhow!("elevation missing"))?;
        let src = gdal::Dataset::open(&path)?;
        let tmp = work.join("dem.tif");
        let pw = [r.bbox[0].to_string(), r.bbox[3].to_string(), r.bbox[2].to_string(), r.bbox[1].to_string()];
        import::translate(
            &src,
            &tmp,
            &["-of", "COG", "-co", "COMPRESS=DEFLATE", "-projwin", &pw[0], &pw[1], &pw[2], &pw[3]],
        )?;
        put(&rel, &tmp, "elevation", &mut entries)?;
    }
    for rel in static_paths(ds) {
        let (path, ..) = ds.file(&rel).ok_or_else(|| anyhow!("{rel} missing"))?;
        let tmp = work.join("static.bin");
        fs::copy(&path, &tmp)?;
        put(&rel, &tmp, "style", &mut entries)?;
    }
    // Whole-region products (search, routing, population) are copied byte for byte, so their
    // manifests (digests, OSM revision) stay valid in the package.
    let loc = location_files(ds, r);
    for (rel, role) in &loc {
        let (path, ..) = ds.file(rel).ok_or_else(|| anyhow!("{rel} missing"))?;
        let tmp = work.join("product.bin");
        fs::copy(&path, &tmp)?;
        put(rel, &tmp, role, &mut entries)?;
    }
    let carried = |role: &str| loc.iter().any(|(_, r)| *r == role);
    if let Some(p) = catalog.get_mut("products").and_then(Value::as_object_mut) {
        if !carried("search") {
            p.remove("search");
        }
        if !carried("routing") {
            p.remove("routing");
        }
    }
    if !carried("population")
        && let Some(ds_list) = catalog.get_mut("datasets").and_then(Value::as_array_mut)
    {
        ds_list.retain(|d| d["kind"] != "population");
    }
    let mut user_layers = Vec::new();
    if let Some(st) = store {
        for lid in &r.user_layers {
            let rec = st.get(lid)?;
            let path = format!("layers/{lid}.{}", if rec.raster.is_some() { "tif" } else { "gpkg" });
            let ub = user_blobs.ok_or_else(|| anyhow!("raster storage unavailable"))?;
            let x = export::export(
                st,
                ub,
                lid,
                if rec.raster.is_some() { Format::Geotiff } else { Format::Gpkg },
                &work.join("layers"),
                None,
            )?;
            put(&path, &x.path, "user-layer", &mut entries)?;
            user_layers.push(UserLayer { path, record: st.get(lid)? });
        }
    }
    // The online basemap for the area, as an offline area of the packaged project.
    let mut basemap_area: Option<Value> = None;
    if let Some(bm) = &r.basemap {
        let p = net.ok_or_else(|| anyhow!("including the basemap needs a connection"))?;
        let root = work.join("basemaps");
        fs::create_dir_all(&root)?;
        let req = crate::basemaps::DownloadRequest {
            job_id: format!("pkg-{id}"),
            kind: bm.kind.clone(),
            provider: bm.provider.clone(),
            bbox: r.bbox,
            minzoom: 0,
            maxzoom: bm.maxzoom.min(r.max_zoom.max(1)),
            style_url: bm.style_url.clone(),
            tiles: bm.tiles.clone(),
            dem: bm.dem.clone(),
            limits: bm.limits.clone(),
        };
        let f = crate::basemaps::download(&req, &root, p, &AtomicBool::new(false), &|_| {})
            .context("the basemap for the area could not be downloaded")?;
        for (rel, path) in files_under(&root.join(&f.file_id))? {
            put(&format!("basemaps/{}/{rel}", f.file_id), &path, BASEMAP_ROLE, &mut entries)?;
        }
        let round = |v: f64| (v * 1e6).round() / 1e6;
        basemap_area = Some(json!({
            "id": format!("off-{}", &id[id.len().saturating_sub(12)..]),
            "kind": bm.kind,
            "provider": bm.provider,
            "name": bm.name.chars().take(100).collect::<String>(),
            "bbox": r.bbox.map(round),
            "minzoom": 0,
            "maxzoom": req.maxzoom,
            "fileId": f.file_id,
            "tiles": f.tiles,
            "bytes": f.bytes,
            "createdAt": now(),
        }));
    }
    // Package catalog: the kept sources and files, re-pinned to this package.
    let version = format!("{}-{}", chrono::Utc::now().format("%Y.%m.%d"), &id[id.len() - 8..]);
    let pkg_id = format!("pkg-{id}");
    catalog["id"] = json!(pkg_id);
    catalog["version"] = json!(version);
    catalog["createdAt"] = json!(now());
    catalog["region"]["bbox"] = json!(r.bbox);
    catalog["region"]["center"] = json!([(r.bbox[0] + r.bbox[2]) / 2.0, (r.bbox[1] + r.bbox[3]) / 2.0]);
    catalog["region"]["name"] = json!(format!("{} (offline package)", r.name.trim()));
    catalog["sources"] = Value::Object(kept_sources);
    catalog["files"] = json!(
        entries
            .iter()
            .filter(|e| e.role != "user-layer" && e.role != BASEMAP_ROLE)
            .map(|e| json!({"path": e.path, "bytes": e.bytes, "sha256": e.sha256}))
            .collect::<Vec<_>>()
    );
    let cat_errors = solvor_contracts::validate("catalog.schema.json", &catalog);
    if !cat_errors.is_empty() {
        bail!("package catalog invalid: {}", cat_errors.join("; "));
    }
    let cat_tmp = work.join("catalog.json");
    fs::write(&cat_tmp, serde_json::to_vec_pretty(&catalog)?)?;
    put("catalog.json", &cat_tmp, "catalog", &mut entries)?;
    let mut project = r.project.clone();
    if project.is_object() {
        project["dataSet"] = json!({"id": pkg_id, "version": version});
        // Offline areas downloaded on this device have no files in the package; the package's
        // own area (when included) replaces them.
        if basemap_area.is_some() && !project["basemaps"].is_object() {
            project["basemaps"] = json!({});
        }
        if project["basemaps"].is_object() {
            project["basemaps"]["offline"] = json!(basemap_area.into_iter().collect::<Vec<_>>());
        }
    }
    let attribution: Vec<String> = {
        let mut a: Vec<String> = catalog["sources"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(_, s)| s["attribution"].as_str().map(str::to_string))
            .collect();
        a.sort();
        a.dedup();
        a
    };
    let total_bytes = entries.iter().map(|e| e.bytes).sum();
    let m = Manifest {
        schema_version: 1,
        id: id.to_string(),
        name: r.name.trim().to_string(),
        created_at: now(),
        coverage: Coverage { bbox: r.bbox, min_zoom: r.min_zoom, max_zoom: r.max_zoom },
        data_set: json!({"id": pkg_id, "version": version, "from": {"id": ds.id(), "version": ds.version()}}),
        project,
        entries,
        user_layers,
        attribution,
        total_bytes,
    };
    m.validate()?;
    Ok(m)
}

// ------------------------------------------------------------------ download and install

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub entry: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub files_done: usize,
    pub files_total: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadOutcome {
    pub complete: bool,
    /// Bytes transferred in this run.
    pub downloaded_bytes: u64,
    /// Bytes continued from partial files of an earlier, interrupted run.
    pub resumed_from_bytes: u64,
    /// Bytes already present in the blob store (shared with other packages/projects).
    pub reused_bytes: u64,
    pub total_bytes: u64,
}

fn part_path(blobs: &Blobs, sha: &str) -> Result<PathBuf> {
    Ok(blobs.tmp_dir()?.join(format!("{sha}.part")))
}

/// Download every missing entry from `{files_base}/{sha256}` with byte-range resume and
/// sha256 verification. Stops early (complete = false) when `cancel` is set.
pub fn download(
    m: &Manifest,
    files_base: &str,
    blobs: &Blobs,
    p: &NetPolicy,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<DownloadOutcome> {
    m.validate()?;
    let mut out = DownloadOutcome {
        complete: false,
        downloaded_bytes: 0,
        resumed_from_bytes: 0,
        reused_bytes: 0,
        total_bytes: m.total_bytes,
    };
    let mut pr = Progress { files_total: m.entries.len(), total_bytes: m.total_bytes, ..Default::default() };
    let client = net::client(&NetPolicy { timeout: std::time::Duration::from_secs(600), ..p.clone() })?;
    let mut seen = HashSet::new();
    for e in &m.entries {
        pr.entry = e.path.clone();
        let first = seen.insert(e.sha256.clone());
        if !first || blobs.has(&e.sha256) {
            if first {
                out.reused_bytes += e.bytes;
            }
            pr.done_bytes += e.bytes;
            pr.files_done += 1;
            progress(&pr);
            continue;
        }
        let part = part_path(blobs, &e.sha256)?;
        let mut attempt = 0;
        let entry_start = pr.done_bytes;
        loop {
            attempt += 1;
            let have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0).min(e.bytes);
            // Progress counts the bytes kept from an interrupted attempt.
            pr.done_bytes = entry_start + have;
            if have > 0 && attempt == 1 {
                out.resumed_from_bytes += have;
            }
            let url = format!("{}/{}", files_base.trim_end_matches('/'), e.sha256);
            net::check_url(&url, p)?;
            let mut req = client.get(&url);
            if have > 0 && have < e.bytes {
                req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
            }
            let mut resp = if have >= e.bytes {
                None
            } else {
                let r = req.send().map_err(|err| anyhow!("download of {} failed: {err}", e.path))?;
                if !r.status().is_success() {
                    bail!("the package server answered HTTP {} for {}", r.status().as_u16(), e.path);
                }
                Some(r)
            };
            let mut f = fs::OpenOptions::new().create(true).append(true).open(&part)?;
            if let Some(r) = resp.as_mut() {
                if have > 0 && r.status().as_u16() != 206 {
                    // The server ignored the range: start over.
                    f.set_len(0)?;
                    f.seek(SeekFrom::Start(0))?;
                    pr.done_bytes = entry_start;
                }
                let mut buf = vec![0u8; 1 << 20];
                loop {
                    if cancel.load(Ordering::SeqCst) {
                        f.flush()?;
                        return Ok(out);
                    }
                    let n = r.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    f.write_all(&buf[..n])?;
                    out.downloaded_bytes += n as u64;
                    pr.done_bytes += n as u64;
                    progress(&pr);
                }
            }
            f.flush()?;
            drop(f);
            if sha256_file(&part)? == e.sha256 {
                blobs.put_verified(&part, &e.sha256)?;
                break;
            }
            let _ = fs::remove_file(&part);
            if attempt >= 2 {
                bail!("{} failed verification twice (corrupt transfer); try again later", e.path);
            }
        }
        pr.files_done += 1;
        progress(&pr);
    }
    out.complete = true;
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPack {
    pub manifest: Manifest,
    pub installed_at: String,
    /// Where the files came from (package server URL or container file name).
    pub source: String,
    /// Local project created from the package.
    pub project_id: Option<String>,
}

pub struct Packs {
    dir: PathBuf,
    pub blobs: Blobs,
}

impl Packs {
    pub fn new(packs_dir: impl Into<PathBuf>, blobs: Blobs) -> Self {
        Self { dir: packs_dir.into(), blobs }
    }

    fn pack_file(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("pack.json")
    }

    /// Record an installed package once every entry is present and verified.
    pub fn install(&self, m: &Manifest, source: &str, project_id: Option<String>) -> Result<InstalledPack> {
        m.validate()?;
        for e in &m.entries {
            if !self.blobs.has(&e.sha256) {
                bail!("{} is not downloaded yet", e.path);
            }
        }
        let p = InstalledPack { manifest: m.clone(), installed_at: now(), source: source.into(), project_id };
        let f = self.pack_file(&m.id);
        fs::create_dir_all(f.parent().expect("pack dir"))?;
        let tmp = f.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&p)?)?;
        fs::rename(&tmp, &f)?;
        Ok(p)
    }

    pub fn set_project(&self, id: &str, project_id: &str) -> Result<()> {
        let mut p = self.get(id)?;
        p.project_id = Some(project_id.into());
        fs::write(self.pack_file(id), serde_json::to_vec_pretty(&p)?)?;
        Ok(())
    }

    pub fn list(&self) -> Vec<InstalledPack> {
        let mut out = Vec::new();
        for e in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if let Ok(b) = fs::read(e.path().join("pack.json"))
                && let Ok(p) = serde_json::from_slice::<InstalledPack>(&b)
            {
                out.push(p);
            }
        }
        out.sort_by(|a, b| a.installed_at.cmp(&b.installed_at));
        out
    }

    pub fn get(&self, id: &str) -> Result<InstalledPack> {
        let b = fs::read(self.pack_file(id)).map_err(|_| anyhow!("package {id} is not installed"))?;
        Ok(serde_json::from_slice(&b)?)
    }

    /// The package as a data set (files resolved to verified blobs).
    pub fn dataset(&self, id: &str) -> Result<DataSet> {
        let p = self.get(id)?;
        let cat_entry = p.manifest.entry("catalog.json").ok_or_else(|| anyhow!("package has no catalog"))?;
        let catalog: Value = serde_json::from_slice(&fs::read(self.blobs.path(&cat_entry.sha256)?)?)?;
        let mut files = HashMap::new();
        for e in &p.manifest.entries {
            files.insert(e.path.clone(), self.blobs.path(&e.sha256)?);
        }
        DataSet::from_package(self.dir.join(id), catalog, files)
    }

    /// Entries whose blob is missing or no longer matches its digest.
    pub fn verify(&self, id: &str) -> Result<Vec<ManifestEntry>> {
        let p = self.get(id)?;
        Ok(p.manifest.entries.iter().filter(|e| !self.blobs.verify(&e.sha256)).cloned().collect())
    }

    /// Remove corrupt blobs so a following download repairs them.
    pub fn drop_corrupt(&self, id: &str) -> Result<Vec<ManifestEntry>> {
        let bad = self.verify(id)?;
        for e in &bad {
            self.blobs.remove(&e.sha256).map_err(|err| {
                anyhow!(
                    "{} could not be removed for repair ({err}); close projects that use it and try again",
                    e.path
                )
            })?;
        }
        Ok(bad)
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let d = self.dir.join(id);
        if d.exists() {
            fs::remove_dir_all(d)?;
        }
        Ok(())
    }

    /// Digests referenced by installed packages.
    pub fn referenced(&self) -> HashSet<String> {
        self.list().into_iter().flat_map(|p| p.manifest.entries.into_iter().map(|e| e.sha256)).collect()
    }

    /// Delete blobs referenced by nothing (packages plus `also_keep`, e.g. raster layers).
    pub fn gc(&self, also_keep: &HashSet<String>) -> Result<(u64, usize)> {
        let keep: HashSet<String> = self.referenced().union(also_keep).cloned().collect();
        let mut freed = 0;
        let mut n = 0;
        for a in
            fs::read_dir(self.blobs.root()).into_iter().flatten().flatten().filter(|e| e.file_name() != "tmp")
        {
            for b in fs::read_dir(a.path()).into_iter().flatten().flatten() {
                for c in fs::read_dir(b.path()).into_iter().flatten().flatten() {
                    let name = c.file_name().to_string_lossy().into_owned();
                    if crate::blobs::valid_digest(&name) && !keep.contains(&name) {
                        freed += c.metadata().map(|m| m.len()).unwrap_or(0);
                        let _ = fs::remove_file(c.path());
                        n += 1;
                    }
                }
            }
        }
        // Partial downloads older than a day are abandoned.
        if let Ok(tmp) = self.blobs.tmp_dir() {
            for e in fs::read_dir(tmp).into_iter().flatten().flatten() {
                let old = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|d| d.as_secs() > 86_400);
                if old {
                    freed += e.metadata().map(|m| m.len()).unwrap_or(0);
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        Ok((freed, n))
    }

    /// Storage summary: per package total and how much is shared with others.
    pub fn usage(&self) -> Value {
        let packs = self.list();
        let mut count: HashMap<String, usize> = HashMap::new();
        for p in &packs {
            for e in &p.manifest.entries {
                *count.entry(e.sha256.clone()).or_default() += 1;
            }
        }
        let (store_bytes, store_files) = self.blobs.usage();
        let list: Vec<Value> = packs
            .iter()
            .map(|p| {
                let mut uniq = HashSet::new();
                let total: u64 = p.manifest.entries.iter().filter(|e| uniq.insert(e.sha256.clone())).map(|e| e.bytes).sum();
                let shared: u64 = p.manifest.entries.iter().filter(|e| count.get(&e.sha256).copied().unwrap_or(0) > 1).map(|e| e.bytes).sum();
                json!({"id": p.manifest.id, "name": p.manifest.name, "bytes": total, "sharedBytes": shared, "installedAt": p.installed_at, "projectId": p.project_id, "coverage": p.manifest.coverage})
            })
            .collect();
        let logical: u64 = list.iter().map(|p| p["bytes"].as_u64().unwrap_or(0)).sum();
        json!({"packages": list, "logicalBytes": logical, "storeBytes": store_bytes, "storeFiles": store_files})
    }
}

// ------------------------------------------------------------------ single-file container

/// Write a package and all its files into one file (for moving between machines).
pub fn write_container(m: &Manifest, blobs: &Blobs, out: &Path) -> Result<u64> {
    m.validate()?;
    let manifest = serde_json::to_vec(m)?;
    let tmp = out.with_extension(format!("{PACKAGE_EXT}.part"));
    let mut f = fs::File::create(&tmp)?;
    f.write_all(CONTAINER_MAGIC)?;
    f.write_all(&(manifest.len() as u64).to_le_bytes())?;
    f.write_all(&manifest)?;
    let mut seen = HashSet::new();
    for e in &m.entries {
        if !seen.insert(&e.sha256) {
            continue;
        }
        let mut src = fs::File::open(blobs.path(&e.sha256)?)
            .with_context(|| format!("{} is not downloaded", e.path))?;
        let n = std::io::copy(&mut src, &mut f)?;
        if n != e.bytes {
            bail!("{} has the wrong size in local storage", e.path);
        }
    }
    f.flush()?;
    drop(f);
    fs::rename(&tmp, out)?;
    Ok(fs::metadata(out)?.len())
}

/// Read a container: every entry is verified while it is copied into the blob store.
pub fn read_container(path: &Path, blobs: &Blobs) -> Result<Manifest> {
    let mut f = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut magic = [0u8; 8];
    f.read_exact(&mut magic).map_err(|_| anyhow!("not a Solvor GIS package file"))?;
    if &magic != CONTAINER_MAGIC {
        bail!("not a Solvor GIS package file");
    }
    let mut lb = [0u8; 8];
    f.read_exact(&mut lb)?;
    let len = u64::from_le_bytes(lb);
    if len > 64 << 20 {
        bail!("package manifest too large");
    }
    let mut mb = vec![0u8; len as usize];
    f.read_exact(&mut mb)?;
    let m: Manifest = serde_json::from_slice(&mb).map_err(|_| anyhow!("the package manifest is damaged"))?;
    m.validate()?;
    let mut seen = HashSet::new();
    for e in &m.entries {
        if !seen.insert(e.sha256.clone()) {
            continue;
        }
        if blobs.has(&e.sha256) {
            f.seek(SeekFrom::Current(e.bytes as i64))?;
            continue;
        }
        let part = part_path(blobs, &e.sha256)?;
        let mut out = fs::File::create(&part)?;
        let mut h = Sha256::new();
        let mut left = e.bytes;
        let mut buf = vec![0u8; 1 << 20];
        while left > 0 {
            let n = f.read(&mut buf[..(left.min(1 << 20)) as usize])?;
            if n == 0 {
                bail!("the package file is truncated at {}", e.path);
            }
            h.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            left -= n as u64;
        }
        drop(out);
        if hex::encode(h.finalize()) != e.sha256 {
            let _ = fs::remove_file(&part);
            bail!("{} in the package file is corrupt", e.path);
        }
        blobs.put_verified(&part, &e.sha256)?;
    }
    Ok(m)
}
