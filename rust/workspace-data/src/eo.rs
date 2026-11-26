//! Imagery operations shared by the desktop and hosted adapters (decision 0019): STAC search
//! results, adding a scene's asset to the project (clipped to an area), the same search over
//! saved records offline, pixel values, dataset time, and a pixel-space preview of an
//! un-georeferenced scan for picking control points.

use anyhow::{Context, Result, anyhow, bail};
use gdal::{Dataset, DriverManager, raster::RasterCreationOptions};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    blobs::Blobs,
    crs,
    import::{self, ImportOptions},
    model::{DatasetKind, DatasetRecord, TimeInfo},
    net::{self, NetPolicy},
    query,
    services::stac,
    store::{FeatureStore, PageRequest},
    time,
};

/// Add one asset of a STAC item to the project as a raster (a COG, clipped to `aoi`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterializeRequest {
    /// Asset href (http/https COG).
    pub href: String,
    /// Footprint properties of the item (`item_id`, `datetime`, `cloud_cover`, `platform`…).
    #[serde(default)]
    pub item: Value,
    #[serde(default)]
    pub asset: Option<String>,
    /// [w, s, e, n] in EPSG:4326.
    #[serde(default)]
    pub aoi: Option<[f64; 4]>,
    #[serde(default)]
    pub name: Option<String>,
}

pub fn materialize(
    store: &dyn FeatureStore,
    blobs: &Blobs,
    r: &MaterializeRequest,
    p: &NetPolicy,
) -> Result<DatasetRecord> {
    if stac::needs_account(&r.href) {
        bail!(
            "this asset needs an account with its provider ({}); add a public copy (e.g. a COG on HTTP) or download it with your account and import the file",
            r.href.split('/').take(3).collect::<Vec<_>>().join("/")
        );
    }
    net::check_url(&r.href, p)?;
    let rc = net::verify_ranges(&r.href, p)?;
    if !rc.supports_ranges {
        bail!("{} does not answer byte-range requests; download it and import the file", net::short(&r.href));
    }
    let it = &r.item;
    let id = it["item_id"].as_str().or(it["id"].as_str()).unwrap_or("scene").to_string();
    let when = it["datetime"].as_str().and_then(|d| time::normalize(d).ok());
    let mut provenance = serde_json::Map::new();
    provenance.insert("provider".into(), json!("STAC"));
    provenance.insert("url".into(), json!(r.href));
    provenance.insert("stacItem".into(), json!(id));
    for k in [
        "collection",
        "cloud_cover",
        "platform",
        "constellation",
        "instruments",
        "processing_level",
        "tile",
        "gsd",
        "self",
    ] {
        if !it[k].is_null() {
            provenance.insert(k.into(), it[k].clone());
        }
    }
    if let Some(a) = &r.asset {
        provenance.insert("asset".into(), json!(a));
    }
    let label = format!(
        "{} acquisition{}",
        it["platform"].as_str().or(it["constellation"].as_str()).unwrap_or("satellite"),
        it["cloud_cover"]
            .as_f64()
            .map(|c| format!(", {c:.1} % cloud over the whole scene"))
            .unwrap_or_default()
    );
    let opts = ImportOptions {
        key: format!("/vsicurl/{}|raster", r.href),
        name: Some(r.name.clone().unwrap_or_else(|| {
            format!("{id}{}", r.asset.as_ref().map(|a| format!(" {a}")).unwrap_or_default())
        })),
        aoi: r.aoi,
        provenance,
        time: when.map(|t| TimeInfo {
            start: Some(t),
            product: "imagery".into(),
            label: Some(label),
            ..Default::default()
        }),
        ..Default::default()
    };
    Ok(import::import(store, blobs, &opts, false)?.dataset)
}

// ------------------------------------------------------------------ elevation for any area

/// Public Copernicus DEM GLO-30 tiles (1° × 1° Cloud Optimized GeoTIFFs, EPSG:4326), the same
/// elevation model as the installed data set, on AWS open data.
pub const COPERNICUS_DEM_BASE: &str = "https://copernicus-dem-30m.s3.amazonaws.com";
pub const COPERNICUS_DEM_ATTRIBUTION: &str = "Copernicus DEM GLO-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018, provided under COPERNICUS by the EU and ESA";
/// Largest area per request, in degrees on each side (at most four tiles).
pub const DEM_MAX_SPAN_DEG: f64 = 1.0;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DemRequest {
    /// [w, s, e, n] in EPSG:4326.
    pub aoi: [f64; 4],
    #[serde(default)]
    pub name: Option<String>,
}

/// The URLs of the Copernicus DEM tiles that cover a box (south-west corner names each tile).
pub fn copernicus_tiles(aoi: [f64; 4]) -> Result<Vec<String>> {
    let [w, s, e, n] = aoi;
    if !(w.is_finite() && s.is_finite() && e.is_finite() && n.is_finite()) || w >= e || s >= n {
        bail!("the area is not a valid box");
    }
    if s < -90.0 || n > 90.0 || w < -180.0 || e > 180.0 {
        bail!("the area is outside the world");
    }
    if e - w > DEM_MAX_SPAN_DEG || n - s > DEM_MAX_SPAN_DEG {
        bail!("the area is too large: zoom in to at most {DEM_MAX_SPAN_DEG}° on each side (about 100 km)");
    }
    let mut out = vec![];
    for lat in (s.floor() as i32)..=((n - 1e-9).floor() as i32) {
        for lon in (w.floor() as i32)..=((e - 1e-9).floor() as i32) {
            let ns = if lat < 0 { format!("S{:02}", -lat) } else { format!("N{lat:02}") };
            let ew = if lon < 0 { format!("W{:03}", -lon) } else { format!("E{lon:03}") };
            let name = format!("Copernicus_DSM_COG_10_{ns}_00_{ew}_00_DEM");
            out.push(format!("{COPERNICUS_DEM_BASE}/{name}/{name}.tif"));
        }
    }
    Ok(out)
}

/// Elevation for an area: the Copernicus DEM tiles under it are read over the network (only the
/// blocks needed), joined, cut to the area and stored as a project raster, which the terrain
/// tools then list as an elevation source. Tiles over open sea do not exist and are skipped.
pub fn elevation_for_area(
    store: &dyn FeatureStore,
    blobs: &Blobs,
    r: &DemRequest,
    p: &NetPolicy,
) -> Result<DatasetRecord> {
    let urls = copernicus_tiles(r.aoi)?;
    let client = net::client(p)?;
    let mut found = vec![];
    for u in &urls {
        let url = net::check_url(u, p)?;
        let resp = client
            .head(url)
            .send()
            .map_err(|e| anyhow!("the elevation service could not be reached ({e})"))?;
        match resp.status().as_u16() {
            200..=299 => found.push(u.clone()),
            403 | 404 => {} // no tile: open sea
            s => bail!("the elevation service answered HTTP {s}; try again later"),
        }
    }
    if found.is_empty() {
        bail!("there is no elevation data here (open sea)");
    }
    let sources: Vec<Dataset> =
        found.iter().map(|u| crate::probe::open_raster(&format!("/vsicurl/{u}"))).collect::<Result<_>>()?;
    let vrt = gdal::programs::raster::build_vrt(None, &sources, None).context("join elevation tiles")?;
    let tmp = blobs.tmp_path("elevation.tif")?;
    let [w, s, e, n] = r.aoi;
    let args: Vec<String> =
        ["-of", "GTiff", "-co", "COMPRESS=DEFLATE", "-co", "PREDICTOR=3", "-co", "TILED=YES", "-projwin"]
            .iter()
            .map(|a| a.to_string())
            .chain([w, n, e, s].iter().map(|v| format!("{v}")))
            .collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    import::translate(&vrt, &tmp, &a)?;
    drop(vrt);
    drop(sources);
    // Heights are metres: recorded on the band of the file (a unit set on the joined tiles does
    // not survive the conversion), so the terrain tools need not ask. The import keeps it.
    {
        let ds = Dataset::open_ex(
            &tmp,
            gdal::DatasetOptions {
                open_flags: gdal::GdalOpenFlags::GDAL_OF_RASTER | gdal::GdalOpenFlags::GDAL_OF_UPDATE,
                ..Default::default()
            },
        )
        .context("record the elevation units")?;
        let band = ds.rasterband(1)?;
        let m = std::ffi::CString::new("metre")?;
        // SAFETY: the band handle is valid while `ds` lives; GDAL copies the string.
        unsafe { gdal_sys::GDALSetRasterUnitType(band.c_rasterband(), m.as_ptr()) };
    }
    let mut provenance = serde_json::Map::new();
    provenance.insert("provider".into(), json!("Copernicus DEM GLO-30 (ESA), AWS open data"));
    provenance.insert("url".into(), json!(found));
    provenance.insert("licence".into(), json!("Copernicus DEM licence"));
    provenance.insert("attribution".into(), json!(COPERNICUS_DEM_ATTRIBUTION));
    provenance.insert("aoi".into(), json!(r.aoi));
    provenance.insert("source".into(), json!("the Copernicus DEM GLO-30 (AWS open data), cut to the view"));
    provenance.insert("verticalDatum".into(), json!("EGM2008"));
    let opts = ImportOptions {
        key: format!("{}|raster", tmp.to_string_lossy()),
        name: Some(r.name.clone().unwrap_or_else(|| "Elevation (Copernicus DEM GLO-30)".into())),
        provenance,
        ..Default::default()
    };
    let out = import::import(store, blobs, &opts, false).map(|r| r.dataset);
    let _ = std::fs::remove_file(&tmp);
    // Heights are metres above EGM2008: recorded so the terrain tools need not ask.
    let mut rec = out?;
    if let Some(ri) = rec.raster.as_mut() {
        ri.unit = Some("metre".into());
    }
    store.update_record(&rec)?;
    Ok(rec)
}

/// The search over a saved footprint layer (works offline): footprints as GeoJSON features.
pub fn offline_search(
    store: &dyn FeatureStore,
    id: &str,
    bbox: Option<[f64; 4]>,
    datetime: Option<&str>,
    max_cloud: Option<f64>,
) -> Result<Value> {
    let rec = store.get(id)?;
    if rec.field("item_id").is_none() {
        bail!("{} is not a saved imagery search", rec.name);
    }
    let sel = query::select(store, &rec, &stac::packaged_query_cloud(bbox, datetime, max_cloud)?)?;
    let page = store.page(
        &rec,
        &PageRequest { fids: Some(sel.ids.clone()), limit: sel.ids.len().max(1), ..Default::default() },
    )?;
    let mut feats: Vec<Value> = page
        .rows
        .iter()
        .map(|f| {
            let geometry = f
                .wkb
                .as_ref()
                .and_then(|w| gdal::vector::Geometry::from_wkb(w).ok())
                .and_then(|g| g.json().ok())
                .and_then(|j| serde_json::from_str::<Value>(&j).ok())
                .unwrap_or(Value::Null);
            json!({"type": "Feature", "id": f.props.get("item_id"), "geometry": geometry, "properties": f.props})
        })
        .collect();
    feats.sort_by(|a, b| a["properties"]["datetime"].as_str().cmp(&b["properties"]["datetime"].as_str()));
    Ok(
        json!({"type": "FeatureCollection", "features": feats, "matched": feats.len(), "offline": true, "dataset": rec.id}),
    )
}

/// Values of every band at a point (EPSG:4326): stored and physical.
pub fn sample(rec: &DatasetRecord, blobs: &Blobs, lon: f64, lat: f64) -> Result<Value> {
    let info = rec.raster.as_ref().ok_or_else(|| anyhow!("{} is not a raster", rec.name))?;
    let path = blobs.path(&info.sha256)?;
    let ds = Dataset::open(&path)?;
    let gt = ds.geo_transform()?;
    let def = crs::crs_definition(rec);
    let (x, y) = crs::Transformer::new("EPSG:4326", &def, None)?.point(lon, lat)?;
    let c = ((x - gt[0]) / gt[1]).floor();
    let r = ((y - gt[3]) / gt[5]).floor();
    let (w, h) = ds.raster_size();
    if c < 0.0 || r < 0.0 || c as usize >= w || r as usize >= h {
        return Ok(json!({"inside": false}));
    }
    let mut bands = Vec::new();
    for i in 1..=ds.raster_count() {
        let b = ds.rasterband(i)?;
        let v = b.read_as::<f64>((c as isize, r as isize), (1, 1), (1, 1), None)?.data()[0];
        let nodata = b.no_data_value().is_some_and(|n| n == v) || v.is_nan();
        let (s, o) = (b.scale().unwrap_or(1.0), b.offset().unwrap_or(0.0));
        bands.push(json!({
            "band": i,
            "name": info.band_names.get(i - 1).cloned().unwrap_or_default(),
            "stored": if nodata { Value::Null } else { json!(v) },
            "value": if nodata { Value::Null } else { json!(v * s + o) },
            "nodata": nodata,
            "unit": b.unit(),
        }));
    }
    Ok(json!({"inside": true, "pixel": [c as i64, r as i64], "bands": bands, "time": rec.time}))
}

/// Set or clear the validity time of a dataset (a manual date for a raster, for example).
pub fn set_time(store: &dyn FeatureStore, id: &str, t: Option<TimeInfo>) -> Result<DatasetRecord> {
    let mut rec = store.get(id)?;
    let t = match t {
        Some(mut t) => {
            for v in [&mut t.start, &mut t.end, &mut t.issued] {
                if let Some(s) = v.as_mut() {
                    *s = time::normalize(s)?;
                }
            }
            if let (Some(a), Some(b)) = (&t.start, &t.end)
                && b <= a
            {
                bail!("the end time must be after the start time");
            }
            for f in [&t.field, &t.end_field].into_iter().flatten() {
                if rec.kind != DatasetKind::Vector || rec.field(f).is_none() {
                    bail!("{} has no field \"{f}\"", rec.name);
                }
            }
            if !["observation", "forecast", "reanalysis", "imagery", "derived"].contains(&t.product.as_str())
            {
                bail!("unknown product type '{}'", t.product);
            }
            Some(t)
        }
        None => None,
    };
    rec.time = t;
    store.update_record(&rec)?;
    store.get(id)
}

/// A PNG of a raster in pixel space (no warping), at most `max` pixels on its longer side,
/// with the scale factor to map preview pixels back to source pixels.
pub fn pixel_preview(rec: &DatasetRecord, blobs: &Blobs, max: usize) -> Result<(Vec<u8>, f64, [usize; 2])> {
    let info = rec.raster.as_ref().ok_or_else(|| anyhow!("{} is not a raster", rec.name))?;
    let ds = Dataset::open(blobs.path(&info.sha256)?)?;
    let (w, h) = ds.raster_size();
    let f = (w.max(h) as f64 / max.max(16) as f64).max(1.0);
    let (pw, ph) = (((w as f64) / f).round().max(1.0) as usize, ((h as f64) / f).round().max(1.0) as usize);
    let n = ds.raster_count().min(3);
    let mem = DriverManager::get_driver_by_name("MEM")?;
    let out = mem.create_with_band_type::<u8, _>("", pw, ph, if n >= 3 { 3 } else { 1 })?;
    for (k, b) in (1..=out.raster_count()).enumerate() {
        let band = ds.rasterband(b)?;
        let buf = band.read_as::<f64>((0, 0), (w, h), (pw, ph), None)?;
        let [lo, hi] =
            info.percentiles.get(k).copied().or(info.stats.get(k).copied()).unwrap_or([0.0, 255.0]);
        let px: Vec<u8> =
            buf.data()
                .iter()
                .map(|v| {
                    if hi > lo { (((v - lo) / (hi - lo)).clamp(0.0, 1.0) * 255.0).round() as u8 } else { 128 }
                })
                .collect();
        let mut b2 = gdal::raster::Buffer::new((pw, ph), px);
        out.rasterband(b)?.write((0, 0), (pw, ph), &mut b2)?;
    }
    let name = format!("/vsimem/solvor-preview-{}.png", ulid::Ulid::generate());
    out.create_copy(&DriverManager::get_driver_by_name("PNG")?, &name, &RasterCreationOptions::new())?;
    let bytes = gdal::vsi::get_vsi_mem_file_bytes_owned(&name).context("png encode")?;
    Ok((bytes, f, [w, h]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copernicus_tiles_cover_the_box() {
        let t = copernicus_tiles([75.7, 26.8, 75.9, 27.0]).unwrap();
        assert_eq!(
            t,
            vec![format!(
                "{COPERNICUS_DEM_BASE}/Copernicus_DSM_COG_10_N26_00_E075_00_DEM/Copernicus_DSM_COG_10_N26_00_E075_00_DEM.tif"
            )]
        );
        let t = copernicus_tiles([-0.5, -0.5, 0.5, 0.5]).unwrap();
        assert_eq!(t.len(), 4);
        assert!(t.iter().any(|u| u.contains("S01_00_W001")));
        assert!(t.iter().any(|u| u.contains("N00_00_E000")));
        assert!(copernicus_tiles([0.0, 0.0, 2.0, 0.5]).is_err());
        assert!(copernicus_tiles([1.0, 0.0, 0.0, 0.5]).is_err());
    }
}
