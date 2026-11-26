//! Basemap files stored with a project: tile files the user brings (PMTiles copied as they are,
//! MBTiles converted to PMTiles) and areas of online basemaps downloaded for use without a
//! network, saved with the style, fonts and sprite they need. Shared by the desktop and the
//! hosted service; each keeps the files under a per-project `basemaps/<fileId>/` folder.
//!
//! A downloaded area follows the provider's limits (tiles, bytes, parallel requests) and sends
//! the app's User-Agent, as OpenFreeMap asks of apps that download areas for offline use.

use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    net::{self, NetPolicy},
    pmtiles::{self, Header, TileType, Writer},
};

pub const META_FILE: &str = "basemap.json";
pub const TILES_FILE: &str = "tiles.pmtiles";
pub const DEM_FILE: &str = "dem.pmtiles";
pub const STYLE_FILE: &str = "style.json";
/// MBTiles files larger than this are refused (they are converted in memory).
pub const MAX_MBTILES_BYTES: u64 = 2 << 30;
/// Glyph ranges saved with a downloaded style: Latin, Greek, Cyrillic, Devanagari and punctuation.
const GLYPH_RANGES: &[&str] =
    &["0-255", "256-511", "512-767", "768-1023", "1024-1279", "2304-2559", "8192-8447", "8448-8703"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BasemapFile {
    pub file_id: String,
    /// "vector" or "raster".
    pub tile_type: String,
    /// mvt, png, jpeg, webp.
    pub format: String,
    /// "openmaptiles", "protomaps" or "other".
    pub schema: String,
    pub minzoom: u8,
    pub maxzoom: u8,
    pub bounds: [f64; 4],
    pub bytes: u64,
    pub tiles: u64,
    pub has_style: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn new_file_id() -> String {
    format!("bmf-{}", crate::model::new_id())
}

/// The folder of one stored basemap.
pub fn file_dir(root: &Path, file_id: &str) -> Result<PathBuf> {
    if !valid_id(file_id) {
        bail!("invalid basemap id");
    }
    Ok(root.join(file_id))
}

/// A file inside a stored basemap (for serving): no parent or absolute components.
pub fn file_path(root: &Path, file_id: &str, rel: &str) -> Result<PathBuf> {
    let dir = file_dir(root, file_id)?;
    let mut p = dir.clone();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains('\\') || part.contains(':') {
            bail!("invalid basemap file path");
        }
        p.push(part);
    }
    Ok(p)
}

pub fn list(root: &Path) -> Vec<BasemapFile> {
    let mut out: Vec<BasemapFile> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| fs::read(e.path().join(META_FILE)).ok())
        .filter_map(|b| serde_json::from_slice(&b).ok())
        .collect();
    out.sort_by(|a, b| a.file_id.cmp(&b.file_id));
    out
}

pub fn remove(root: &Path, file_id: &str) -> Result<()> {
    let dir = file_dir(root, file_id)?;
    if dir.exists() {
        fs::remove_dir_all(&dir).with_context(|| format!("could not delete {}", dir.display()))?;
    }
    Ok(())
}

/// Layer layout of vector tiles, from their layer names.
pub fn schema_of(layer_ids: &[String]) -> &'static str {
    let has = |x: &str| layer_ids.iter().any(|l| l == x);
    if has("transportation") && has("place") && has("water") {
        "openmaptiles"
    } else if has("roads") && has("places") && has("earth") {
        "protomaps"
    } else {
        "other"
    }
}

fn layer_ids(meta: &Value) -> Vec<String> {
    meta["vector_layers"]
        .as_array()
        .map(|a| a.iter().filter_map(|l| l["id"].as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn kind_of(t: TileType) -> &'static str {
    if t == TileType::Mvt { "vector" } else { "raster" }
}

fn write_meta(dir: &Path, f: &BasemapFile) -> Result<()> {
    fs::write(dir.join(META_FILE), serde_json::to_vec_pretty(f)?)?;
    Ok(())
}

fn describe(
    dir: &Path,
    file_id: &str,
    name: Option<String>,
    attribution: Option<String>,
) -> Result<BasemapFile> {
    let path = dir.join(TILES_FILE);
    let mut r = pmtiles::Reader::open(&path)?;
    let h = r.header.clone();
    let meta: Value = r.metadata().ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let b = h.bounds();
    let bounds =
        if b.iter().all(|v| v.is_finite()) && b[2] > b[0] { b } else { [-180.0, -85.0511, 180.0, 85.0511] };
    Ok(BasemapFile {
        file_id: file_id.to_string(),
        tile_type: kind_of(h.tile_type).into(),
        format: h.tile_type.name().into(),
        schema: if h.tile_type == TileType::Mvt {
            schema_of(&layer_ids(&meta)).into()
        } else {
            "other".into()
        },
        minzoom: h.min_zoom,
        maxzoom: h.max_zoom,
        bounds,
        bytes: fs::metadata(&path)?.len(),
        tiles: h.addressed_tiles,
        has_style: dir.join(STYLE_FILE).exists(),
        name: name.or_else(|| meta["name"].as_str().map(str::to_string)),
        attribution: attribution.or_else(|| meta["attribution"].as_str().map(str::to_string)),
    })
}

// ------------------------------------------------------------------ import

/// Store a PMTiles file (copied) or an MBTiles file (converted) under `root`.
pub fn import_file(src: &Path, root: &Path) -> Result<BasemapFile> {
    let mut head = [0u8; 16];
    fs::File::open(src)?
        .read_exact(&mut head)
        .map_err(|_| anyhow!("the file is too small to be a tile file"))?;
    let id = new_file_id();
    let dir = root.join(&id);
    fs::create_dir_all(&dir)?;
    let done = (|| -> Result<BasemapFile> {
        if &head[0..7] == b"PMTiles" {
            pmtiles::Reader::open(src).context("this PMTiles file cannot be read")?;
            if fs::hard_link(src, dir.join(TILES_FILE)).is_err() {
                fs::copy(src, dir.join(TILES_FILE))?;
            }
        } else if &head[..] == b"SQLite format 3\0" {
            mbtiles_to_pmtiles(src, &dir.join(TILES_FILE))?;
        } else {
            bail!("this is not a PMTiles or MBTiles file");
        }
        let f = describe(&dir, &id, None, None)?;
        write_meta(&dir, &f)?;
        Ok(f)
    })();
    if done.is_err() {
        let _ = fs::remove_dir_all(&dir);
    }
    done
}

fn mbtiles_to_pmtiles(src: &Path, out: &Path) -> Result<()> {
    if fs::metadata(src)?.len() > MAX_MBTILES_BYTES {
        bail!(
            "MBTiles files over {} GB are not supported; convert it to PMTiles first",
            MAX_MBTILES_BYTES >> 30
        );
    }
    let conn = rusqlite::Connection::open_with_flags(src, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .context("this MBTiles file cannot be opened")?;
    let mut meta = serde_json::Map::new();
    {
        let mut st = conn
            .prepare("SELECT name, value FROM metadata")
            .context("the MBTiles file has no metadata table")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for (k, v) in rows.flatten() {
            if k == "json" {
                if let Ok(Value::Object(o)) = serde_json::from_str::<Value>(&v) {
                    meta.extend(o);
                }
            } else {
                meta.insert(k, Value::String(v));
            }
        }
    }
    let format = meta.get("format").and_then(Value::as_str).unwrap_or("png").to_ascii_lowercase();
    let tile_type = match format.as_str() {
        "pbf" | "mvt" => TileType::Mvt,
        "jpg" | "jpeg" => TileType::Jpeg,
        "webp" => TileType::Webp,
        _ => TileType::Png,
    };
    let mut w = Writer::new();
    let mut gzipped = false;
    let mut st = conn
        .prepare("SELECT zoom_level, tile_column, tile_row, tile_data FROM tiles")
        .context("the MBTiles file has no tiles table")?;
    let rows = st.query_map([], |r| {
        Ok((r.get::<_, u8>(0)?, r.get::<_, u32>(1)?, r.get::<_, u32>(2)?, r.get::<_, Vec<u8>>(3)?))
    })?;
    for row in rows {
        let (z, x, tms_y, data) = row?;
        if z > pmtiles::MAX_ZOOM || data.is_empty() {
            continue;
        }
        gzipped |= data.starts_with(&[0x1f, 0x8b]);
        let y = (1u32 << z) - 1 - tms_y.min((1u32 << z) - 1);
        w.add(pmtiles::zxy_to_id(z, x, y), data);
    }
    if w.is_empty() {
        bail!("the MBTiles file has no tiles");
    }
    let bounds = meta
        .get("bounds")
        .and_then(Value::as_str)
        .map(|b| b.split(',').filter_map(|v| v.trim().parse::<f64>().ok()).collect::<Vec<_>>())
        .filter(|v| v.len() == 4)
        .map(|v| [v[0], v[1], v[2], v[3]])
        .unwrap_or([-180.0, -85.0511, 180.0, 85.0511]);
    let template = template(tile_type, if tile_type == TileType::Mvt && gzipped { 2 } else { 1 });
    w.finish(out, &template, &serde_json::to_vec(&Value::Object(meta))?, bounds)?;
    Ok(())
}

fn template(tile_type: TileType, tile_compression: u8) -> Header {
    Header {
        root_offset: 0,
        root_length: 0,
        metadata_offset: 0,
        metadata_length: 0,
        leaf_offset: 0,
        leaf_length: 0,
        data_offset: 0,
        data_length: 0,
        addressed_tiles: 0,
        tile_entries: 0,
        tile_contents: 0,
        clustered: true,
        internal_compression: 2,
        tile_compression,
        tile_type,
        min_zoom: 0,
        max_zoom: 0,
        min_lon_e7: 0,
        min_lat_e7: 0,
        max_lon_e7: 0,
        max_lat_e7: 0,
        center_zoom: 0,
        center_lon_e7: 0,
        center_lat_e7: 0,
    }
}

// ------------------------------------------------------------------ download

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadLimits {
    pub max_tiles: u64,
    pub max_bytes: u64,
    pub parallel: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DemTiles {
    pub tiles: Vec<String>,
    pub maxzoom: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRequest {
    pub job_id: String,
    pub kind: String,
    pub provider: String,
    pub bbox: [f64; 4],
    pub minzoom: u8,
    pub maxzoom: u8,
    #[serde(default)]
    pub style_url: Option<String>,
    #[serde(default)]
    pub tiles: Option<Vec<String>>,
    #[serde(default)]
    pub dem: Option<DemTiles>,
    pub limits: DownloadLimits,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub job_id: String,
    pub state: &'static str,
    pub done_tiles: u64,
    pub total_tiles: u64,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

type Job = (u64, String);

/// The tiles of a box and zoom range as (tile id, URL), XYZ order.
fn plan_tiles(template: &str, bbox: [f64; 4], minz: u8, maxz: u8) -> Vec<Job> {
    let mut out = Vec::new();
    for z in minz..=maxz {
        let (x0, y0, x1, y1) = pmtiles::tile_range(bbox, z);
        for x in x0..=x1 {
            for y in y0..=y1 {
                let url = template
                    .replace("{z}", &z.to_string())
                    .replace("{x}", &x.to_string())
                    .replace("{y}", &y.to_string());
                out.push((pmtiles::zxy_to_id(z, x, y), url));
            }
        }
    }
    out
}

/// Fetch tiles with at most `parallel` requests at a time. Missing tiles (404/204) are skipped.
#[allow(clippy::too_many_arguments)]
fn fetch_tiles(
    jobs: Vec<Job>,
    p: &NetPolicy,
    parallel: usize,
    max_bytes: u64,
    cancel: &AtomicBool,
    bytes: &AtomicU64,
    done: &AtomicU64,
    tick: &(dyn Fn() + Sync),
) -> Result<Vec<(u64, Vec<u8>)>> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<(u64, Vec<u8>)>> = Mutex::new(Vec::with_capacity(jobs.len()));
    let failure: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..parallel.clamp(1, 8) {
            s.spawn(|| {
                let client = match net::client(p) {
                    Ok(c) => c,
                    Err(e) => {
                        *failure.lock().expect("lock") = Some(e);
                        return;
                    }
                };
                loop {
                    if cancel.load(Ordering::Relaxed) || failure.lock().expect("lock").is_some() {
                        return;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((id, url)) = jobs.get(i) else { return };
                    let r = (|| -> Result<Option<Vec<u8>>> {
                        net::check_url(url, p)?;
                        let mut tries = 0;
                        loop {
                            let resp = client.get(url).send();
                            match resp {
                                Ok(r) if r.status().as_u16() == 404 || r.status().as_u16() == 204 => return Ok(None),
                                Ok(r) if r.status().is_success() => {
                                    let mut buf = Vec::new();
                                    r.take(16 << 20).read_to_end(&mut buf)?;
                                    return Ok(Some(buf));
                                }
                                Ok(r) if (r.status().as_u16() == 429 || r.status().is_server_error()) && tries < 3 => {
                                    tries += 1;
                                    std::thread::sleep(std::time::Duration::from_millis(500 * tries));
                                }
                                Ok(r) => bail!("{} answered HTTP {}", net::short(url), r.status().as_u16()),
                                Err(_) if tries < 3 => {
                                    tries += 1;
                                    std::thread::sleep(std::time::Duration::from_millis(500 * tries));
                                }
                                Err(e) => bail!("could not download {}: {e}", net::short(url)),
                            }
                        }
                    })();
                    match r {
                        Ok(Some(b)) => {
                            let total = bytes.fetch_add(b.len() as u64, Ordering::Relaxed) + b.len() as u64;
                            if total > max_bytes {
                                *failure.lock().expect("lock") = Some(anyhow!(
                                    "the area is larger than the provider's {} MB limit per download; choose a smaller area or less detail",
                                    max_bytes >> 20
                                ));
                                return;
                            }
                            out.lock().expect("lock").push((*id, b));
                        }
                        Ok(None) => {}
                        Err(e) => {
                            *failure.lock().expect("lock") = Some(e);
                            return;
                        }
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                    tick();
                }
            });
        }
    });
    if let Some(e) = failure.into_inner().expect("lock") {
        return Err(e);
    }
    if cancel.load(Ordering::Relaxed) {
        bail!("the download was cancelled");
    }
    Ok(out.into_inner().expect("lock"))
}

fn gzip(b: &[u8]) -> Result<Vec<u8>> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(b)?;
    Ok(e.finish()?)
}

fn write_archive(
    path: &Path,
    tiles: Vec<(u64, Vec<u8>)>,
    tile_type: TileType,
    meta: &Value,
    bbox: [f64; 4],
) -> Result<u64> {
    if tiles.is_empty() {
        bail!("the provider has no tiles in this area");
    }
    let mut w = Writer::new();
    let compress = tile_type == TileType::Mvt;
    for (id, b) in tiles {
        let data = if compress && !b.starts_with(&[0x1f, 0x8b]) { gzip(&b)? } else { b };
        w.add(id, data);
    }
    let n = w.len() as u64;
    w.finish(path, &template(tile_type, if compress { 2 } else { 1 }), &serde_json::to_vec(meta)?, bbox)?;
    Ok(n)
}

fn tile_type_of(template: &str) -> TileType {
    let t = template.to_ascii_lowercase();
    if t.contains(".jpg") || t.contains(".jpeg") {
        TileType::Jpeg
    } else if t.contains(".webp") {
        TileType::Webp
    } else if t.contains(".png") {
        TileType::Png
    } else {
        TileType::Mvt
    }
}

/// Download an area of an online basemap into `root/<new fileId>/`.
pub fn download(
    req: &DownloadRequest,
    root: &Path,
    p: &NetPolicy,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<BasemapFile> {
    let b = req.bbox;
    if !(b.iter().all(|v| v.is_finite()) && b[0] < b[2] && b[1] < b[3] && b[0] >= -180.0 && b[2] <= 180.0) {
        bail!("the area is not a valid box");
    }
    let maxz = req.maxzoom.min(18);
    let minz = req.minzoom.min(maxz);
    // What to fetch: the main tiles (vector source of the style, or raster tiles) and, for
    // terrain, the elevation tiles.
    let mut style: Option<Value> = None;
    let mut vector_meta = json!({});
    let (main_template, main_max) = if let Some(url) = &req.style_url {
        let (s, _) = net::get_json(url, p).context("the map style could not be loaded")?;
        let (sid, src) = s["sources"]
            .as_object()
            .and_then(|o| o.iter().find(|(_, v)| v["type"] == "vector"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .ok_or_else(|| anyhow!("the map style has no vector tiles to download"))?;
        let tilejson = if let Some(u) = src["url"].as_str() {
            net::get_json(&abs_url(u, url), p).context("the tile description could not be loaded")?.0
        } else {
            src.clone()
        };
        let t = tilejson["tiles"][0]
            .as_str()
            .ok_or_else(|| anyhow!("the tile description has no tile address"))?
            .to_string();
        let mz = tilejson["maxzoom"].as_u64().unwrap_or(14) as u8;
        vector_meta = json!({
            "name": req.provider,
            "attribution": tilejson["attribution"].clone(),
            "vector_layers": tilejson["vector_layers"].clone(),
        });
        let mut s2 = s.clone();
        s2["__source"] = json!(sid);
        style = Some(s2);
        (abs_url(&t, url), mz)
    } else if let Some(t) = req.tiles.as_ref().and_then(|t| t.first()) {
        (t.clone(), 18)
    } else {
        bail!("nothing to download: the provider has no style or tiles");
    };
    let main_z = maxz.min(main_max);
    let main_jobs = plan_tiles(&main_template, b, minz, main_z);
    let dem_jobs = req
        .dem
        .as_ref()
        .and_then(|d| d.tiles.first().map(|t| plan_tiles(t, b, minz, maxz.min(d.maxzoom))))
        .unwrap_or_default();
    let total = (main_jobs.len() + dem_jobs.len()) as u64;
    if total > req.limits.max_tiles {
        bail!(
            "the area needs {total} tiles, more than the provider's {} per download; choose a smaller area or less detail",
            req.limits.max_tiles
        );
    }
    let bytes = AtomicU64::new(0);
    let done = AtomicU64::new(0);
    let report = |state: &'static str| {
        progress(Progress {
            job_id: req.job_id.clone(),
            state,
            done_tiles: done.load(Ordering::Relaxed),
            total_tiles: total,
            bytes: bytes.load(Ordering::Relaxed),
            message: None,
        })
    };
    let last = Mutex::new(std::time::Instant::now());
    let tick = || {
        let mut l = last.lock().expect("lock");
        if l.elapsed().as_millis() >= 200 {
            *l = std::time::Instant::now();
            report("downloading");
        }
    };
    report("downloading");
    let mut np = p.clone();
    np.max_bytes = 16 << 20;
    let main =
        fetch_tiles(main_jobs, &np, req.limits.parallel, req.limits.max_bytes, cancel, &bytes, &done, &tick)?;
    let dem = if dem_jobs.is_empty() {
        Vec::new()
    } else {
        fetch_tiles(dem_jobs, &np, req.limits.parallel, req.limits.max_bytes, cancel, &bytes, &done, &tick)?
    };
    report("writing");

    let id = new_file_id();
    let dir = root.join(&id);
    fs::create_dir_all(&dir)?;
    let res = (|| -> Result<BasemapFile> {
        let tt = if style.is_some() { TileType::Mvt } else { tile_type_of(&main_template) };
        let meta = if style.is_some() { vector_meta.clone() } else { json!({"name": req.provider}) };
        write_archive(&dir.join(TILES_FILE), main, tt, &meta, b)?;
        if !dem.is_empty() {
            write_archive(
                &dir.join(DEM_FILE),
                dem,
                TileType::Png,
                &json!({"name": "terrarium", "encoding": "terrarium"}),
                b,
            )?;
        }
        if let Some(s) = &style {
            save_style(s, req.style_url.as_deref().unwrap_or(""), &dir, p, cancel)?;
        }
        let mut f = describe(&dir, &id, Some(req.provider.clone()), None)?;
        f.bytes = dir_size(&dir);
        write_meta(&dir, &f)?;
        Ok(f)
    })();
    match res {
        Ok(f) => {
            report("done");
            Ok(f)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

fn dir_size(dir: &Path) -> u64 {
    let mut n = 0;
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        n += if p.is_dir() { dir_size(&p) } else { fs::metadata(&p).map(|m| m.len()).unwrap_or(0) };
    }
    n
}

fn abs_url(u: &str, base: &str) -> String {
    url::Url::parse(base)
        .ok()
        .and_then(|b| b.join(u).ok())
        .map(|x| x.to_string().replace("%7B", "{").replace("%7D", "}"))
        .unwrap_or_else(|| u.to_string())
}

/// Save the style with local addresses (`{base}` is replaced by the app when it loads), the
/// fonts its labels use and its sprite. Sources other than the downloaded vector source, and
/// the layers that use them, are left out.
fn save_style(style: &Value, style_url: &str, dir: &Path, p: &NetPolicy, cancel: &AtomicBool) -> Result<()> {
    let sid = style["__source"].as_str().unwrap_or("").to_string();
    let mut s = style.clone();
    if let Some(o) = s.as_object_mut() {
        o.remove("__source");
    }
    let attribution = s["sources"][&sid]["attribution"].clone();
    s["sources"] = json!({ sid.clone(): { "type": "vector", "url": "pmtiles://{base}/tiles.pmtiles", "attribution": attribution } });
    let layers: Vec<Value> = s["layers"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|l| l.get("source").is_none_or(|v| v.as_str() == Some(sid.as_str())))
        .collect();
    // Fonts named in the layers (plain lists; expressions keep the installed fallback).
    let mut fonts: BTreeSet<String> = BTreeSet::new();
    for l in &layers {
        if let Some(a) = l["layout"]["text-font"].as_array()
            && a.iter().all(Value::is_string)
        {
            fonts.extend(a.iter().filter_map(|f| f.as_str().map(str::to_string)));
        }
    }
    s["layers"] = Value::Array(layers);
    if let Some(glyphs) = style["glyphs"].as_str() {
        let tpl = abs_url(glyphs, style_url);
        let p2 = Arc::new(p.clone());
        for font in &fonts {
            for range in GLYPH_RANGES {
                if cancel.load(Ordering::Relaxed) {
                    bail!("the download was cancelled");
                }
                let url = tpl.replace("{fontstack}", &urlencode(font)).replace("{range}", range);
                if let Ok(f) = net::get(&url, &p2) {
                    let d = dir.join("fonts").join(safe_name(font));
                    fs::create_dir_all(&d)?;
                    fs::write(d.join(format!("{range}.pbf")), f.bytes)?;
                }
            }
        }
        s["glyphs"] = json!("{base}/fonts/{fontstack}/{range}.pbf");
    }
    let sprite = match &style["sprite"] {
        Value::String(u) => Some(u.clone()),
        Value::Array(a) => a.first().and_then(|x| x["url"].as_str().map(str::to_string)),
        _ => None,
    };
    if let Some(sp) = sprite {
        let base = abs_url(&sp, style_url);
        let mut ok = false;
        for suffix in [".json", ".png", "@2x.json", "@2x.png"] {
            if let Ok(f) = net::get(&format!("{base}{suffix}"), p) {
                fs::write(dir.join(format!("sprite{suffix}")), f.bytes)?;
                ok = true;
            }
        }
        if ok {
            s["sprite"] = json!("{base}/sprite");
        } else if let Some(o) = s.as_object_mut() {
            o.remove("sprite");
        }
    }
    fs::write(dir.join(STYLE_FILE), serde_json::to_vec(&s)?)?;
    Ok(())
}

/// Font folder names as saved (the app asks for the same name, percent-decoded).
fn safe_name(font: &str) -> String {
    font.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).collect()
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_are_recognised() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(schema_of(&v(&["water", "transportation", "place", "building"])), "openmaptiles");
        assert_eq!(schema_of(&v(&["earth", "roads", "places", "water"])), "protomaps");
        assert_eq!(schema_of(&v(&["parcels"])), "other");
    }

    #[test]
    fn file_paths_stay_inside_the_basemap() {
        let root = Path::new("/r");
        assert!(file_path(root, "bmf-1", "tiles.pmtiles").is_ok());
        assert!(file_path(root, "bmf-1", "fonts/Noto Sans Regular/0-255.pbf").is_ok());
        assert!(file_path(root, "bmf-1", "../x").is_err());
        assert!(file_path(root, "../x", "tiles.pmtiles").is_err());
        assert!(file_path(root, "bmf-1", "a//b").is_err());
    }

    #[test]
    fn tile_plans_cover_the_box() {
        let jobs = plan_tiles("https://t/{z}/{x}/{y}.pbf", [4.33, 51.99, 4.39, 52.03], 0, 3);
        assert_eq!(jobs.len(), 4);
        assert!(jobs.iter().any(|(_, u)| u == "https://t/0/0/0.pbf"));
    }

    /// Live download from the free providers (network; run with `--ignored`).
    #[test]
    #[ignore]
    fn downloads_small_areas_from_the_providers() {
        let root = std::env::temp_dir().join(format!("sgis-bm-dl-{}", std::process::id()));
        let p = NetPolicy::default();
        let cancel = AtomicBool::new(false);
        let limits = DownloadLimits { max_tiles: 3000, max_bytes: 50 << 20, parallel: 4 };
        let bbox = [4.35, 52.005, 4.365, 52.015];
        let street = DownloadRequest {
            job_id: "t1".into(),
            kind: "street".into(),
            provider: "openfreemap-liberty".into(),
            bbox,
            minzoom: 0,
            maxzoom: 14,
            style_url: Some("https://tiles.openfreemap.org/styles/liberty".into()),
            tiles: None,
            dem: None,
            limits: limits.clone(),
        };
        let seen = Mutex::new(0u32);
        let f = download(&street, &root, &p, &cancel, &|_| *seen.lock().unwrap() += 1).unwrap();
        assert_eq!((f.tile_type.as_str(), f.schema.as_str(), f.maxzoom), ("vector", "openmaptiles", 14));
        assert!(f.has_style && f.tiles >= 15, "{f:?}");
        let dir = root.join(&f.file_id);
        let style: Value = serde_json::from_slice(&fs::read(dir.join(STYLE_FILE)).unwrap()).unwrap();
        assert_eq!(style["glyphs"], "{base}/fonts/{fontstack}/{range}.pbf");
        assert!(dir.join("fonts").join("Noto Sans Regular").join("0-255.pbf").exists());
        assert!(dir.join("sprite.json").exists() && dir.join("sprite@2x.png").exists());
        assert!(*seen.lock().unwrap() >= 2);
        let sat = DownloadRequest {
            job_id: "t2".into(),
            kind: "satellite".into(),
            provider: "eox-s2cloudless-2016".into(),
            style_url: None,
            tiles: Some(vec![
                "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless_3857/default/g/{z}/{y}/{x}.jpg".into(),
            ]),
            maxzoom: 12,
            ..street.clone()
        };
        let s = download(&sat, &root, &p, &cancel, &|_| {}).unwrap();
        assert_eq!((s.tile_type.as_str(), s.format.as_str()), ("raster", "jpeg"));
        let ter = DownloadRequest {
            job_id: "t3".into(),
            kind: "terrain".into(),
            provider: "openfreemap-positron-hillshade".into(),
            style_url: Some("https://tiles.openfreemap.org/styles/positron".into()),
            dem: Some(DemTiles {
                tiles: vec!["https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png".into()],
                maxzoom: 12,
            }),
            maxzoom: 12,
            ..street.clone()
        };
        let t = download(&ter, &root, &p, &cancel, &|_| {}).unwrap();
        assert!(root.join(&t.file_id).join(DEM_FILE).exists());
        let too_big = DownloadRequest { bbox: [3.3, 50.7, 7.3, 53.6], ..street.clone() };
        assert!(
            format!("{:#}", download(&too_big, &root, &p, &cancel, &|_| {}).unwrap_err())
                .contains("per download")
        );
        assert_eq!(list(&root).len(), 3);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn mbtiles_convert_to_pmtiles() {
        let dir = std::env::temp_dir().join(format!("sgis-mbtiles-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("t.mbtiles");
        let c = rusqlite::Connection::open(&src).unwrap();
        c.execute_batch(
            "CREATE TABLE metadata (name TEXT, value TEXT); CREATE TABLE tiles (zoom_level INTEGER, tile_column INTEGER, tile_row INTEGER, tile_data BLOB);
             INSERT INTO metadata VALUES ('format','png'),('bounds','4.3,51.9,4.4,52.1'),('name','Test'),('attribution','© Test');",
        )
        .unwrap();
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        // TMS row 0 at zoom 1 is the southern row (XYZ y = 1).
        c.execute("INSERT INTO tiles VALUES (1, 1, 0, ?1)", [&png]).unwrap();
        c.execute("INSERT INTO tiles VALUES (0, 0, 0, ?1)", [&png]).unwrap();
        drop(c);
        let root = dir.join("basemaps");
        let f = import_file(&src, &root).unwrap();
        assert_eq!(f.tile_type, "raster");
        assert_eq!(f.format, "png");
        assert_eq!((f.minzoom, f.maxzoom, f.tiles), (0, 1, 2));
        assert_eq!(f.name.as_deref(), Some("Test"));
        let mut r = pmtiles::Reader::open(&root.join(&f.file_id).join(TILES_FILE)).unwrap();
        assert_eq!(r.tile(1, 1, 1).unwrap(), Some(png.clone()));
        assert_eq!(r.tile(1, 1, 0).unwrap(), None);
        assert_eq!(list(&root).len(), 1);
        remove(&root, &f.file_id).unwrap();
        assert!(list(&root).is_empty());
        assert!(import_file(&dir.join("t.mbtiles").with_extension("missing"), &root).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
