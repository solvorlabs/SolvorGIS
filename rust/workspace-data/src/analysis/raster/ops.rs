//! Per-pixel raster tools on a target grid.

use std::{collections::BTreeMap, path::Path};

use gdal::{Dataset, vector::Geometry};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{
    Grid, NODATA, OnGrid, OutType, R, Raster, RasterWriter, Resampling, calc, default_nodata, grid_args,
    mask_polygons, sensor, strips, warp,
};
use crate::{
    analysis::{
        Ctx, JobError, LayerFile, Options, RunOutput,
        io::{self, Working, err},
    },
    crs::Transformer,
};

// ------------------------------------------------------------------ shared

/// The base grid, cut to `options.aoi` (snapped outward to whole pixels).
pub fn target_grid(base: &Grid, aoi: Option<[f64; 4]>) -> R<Grid> {
    let Some(a) = aoi else { return Ok(base.clone()) };
    let b = Transformer::new("EPSG:4326", &base.crs, Some(a)).and_then(|t| t.bbox(a)).map_err(err)?;
    window_for(base, b).ok_or_else(|| {
        JobError::new("invalid_input", "the chosen area does not overlap the raster")
            .action("Choose an area inside the raster's extent.")
    })
}

/// The pixel window of `base` covering bbox `b` (grid CRS), clipped to the grid.
pub fn window_for(base: &Grid, b: [f64; 4]) -> Option<Grid> {
    let (rx, ry) = base.res();
    let c0 = ((b[0] - base.gt[0]) / rx).floor().max(0.0);
    let c1 = ((b[2] - base.gt[0]) / rx).ceil().min(base.width as f64);
    let r0 = ((b[3] - base.gt[3]) / ry).floor().max(0.0);
    let r1 = ((b[1] - base.gt[3]) / ry).ceil().min(base.height as f64);
    (c1 > c0 && r1 > r0)
        .then(|| base.window(c0 as isize, r0 as isize, (c1 - c0) as usize, (r1 - r0) as usize))
}

fn label_of(r: &Raster, band: usize) -> String {
    let b = &r.bands[band - 1];
    if b.name.is_empty() { format!("band {band}") } else { b.name.clone() }
}

fn put(stats: &mut Map<String, Value>, k: &str, v: Value) {
    stats.insert(k.into(), v);
}

/// Describe an existing GeoTIFF result (warp-based tools): digest over grid and values.
pub fn describe(
    path: &Path,
    stats: Map<String, Value>,
    warnings: Vec<String>,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let ds = Dataset::open(path).map_err(err)?;
    let grid = Grid::of(&ds, "the result")?;
    let mut h = Sha256::new();
    h.update(grid.crs.as_bytes());
    for v in grid.gt {
        h.update(v.to_le_bytes());
    }
    h.update((grid.width as u64).to_le_bytes());
    h.update((grid.height as u64).to_le_bytes());
    let n = ds.raster_count();
    let mut bands = Vec::new();
    for bi in 1..=n {
        let b = ds.rasterband(bi).map_err(err)?;
        let nd = b.no_data_value();
        let (mut valid, mut sum, mut lo, mut hi) = (0u64, 0.0, f64::INFINITY, f64::NEG_INFINITY);
        for (row0, rows) in strips(&grid, ctx, "checking result") {
            let buf = b
                .read_as::<f64>((0, row0 as isize), (grid.width, rows), (grid.width, rows), None)
                .map_err(err)?;
            h.update((bi as u32).to_le_bytes());
            for v in buf.data() {
                h.update(v.to_le_bytes());
                if v.is_finite() && nd.is_none_or(|n| *v != n) {
                    valid += 1;
                    sum += v;
                    lo = lo.min(*v);
                    hi = hi.max(*v);
                }
            }
            ctx.step((row0 + rows) as u64)?;
        }
        bands.push(json!({"valid": valid, "min": (valid > 0).then_some(lo), "max": (valid > 0).then_some(hi), "mean": (valid > 0).then(|| sum / valid as f64)}));
    }
    let mut stats = stats;
    stats.insert("grid".into(), grid.to_json());
    stats.insert("cells".into(), json!(grid.cells()));
    stats.insert("bands".into(), Value::Array(bands));
    Ok(RunOutput {
        kind: "raster".into(),
        path: path.to_path_buf(),
        layer: String::new(),
        feature_count: 0,
        geometry_type: "None".into(),
        fields: vec![],
        crs: grid.crs.clone(),
        working_crs: grid.crs,
        digest: hex::encode(h.finalize()),
        stats,
        warnings,
    })
}

/// Physical values of a band on the grid with an explicit [scale, offset].
fn read_scaled(on: &OnGrid, band: usize, so: (f64, f64), row0: usize, rows: usize, w: usize) -> R<Vec<f64>> {
    let mut v = on.read(band, row0, rows, w, true)?;
    for x in &mut v {
        *x = *x * so.0 + so.1;
    }
    Ok(v)
}

/// Load polygons of a vector input into a raster CRS.
pub fn polygons_in(
    file: &LayerFile,
    crs: &str,
    filter: Option<&str>,
    o: &Options,
    ctx: &mut Ctx,
) -> R<Vec<(io::Feat, Vec<crate::model::FieldDef>)>> {
    let meta = io::open(file, o.aoi)?;
    let w = Working {
        def: crs.to_string(),
        kind: "native",
        aoi: meta.extent.unwrap_or([-180.0, -90.0, 180.0, 90.0]),
    };
    let layer = io::load(&meta, &w, filter, o, ctx)?;
    let fields = layer.fields.clone();
    Ok(layer.feats.into_iter().map(|f| (f, fields.clone())).collect())
}

// ------------------------------------------------------------------ spectral indices

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IndexKind {
    Ndvi,
    Ndwi,
    Mndwi,
    Ndbi,
    Ndmi,
    Nbr,
    Savi,
    Evi,
}

impl IndexKind {
    pub fn roles(self) -> &'static [&'static str] {
        match self {
            IndexKind::Ndvi | IndexKind::Savi => &["nir", "red"],
            IndexKind::Ndwi => &["green", "nir"],
            IndexKind::Mndwi => &["green", "swir1"],
            IndexKind::Ndbi => &["swir1", "nir"],
            IndexKind::Ndmi => &["nir", "swir1"],
            IndexKind::Nbr => &["nir", "swir2"],
            IndexKind::Evi => &["nir", "red", "blue"],
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            IndexKind::Ndvi => "NDVI",
            IndexKind::Ndwi => "NDWI",
            IndexKind::Mndwi => "MNDWI",
            IndexKind::Ndbi => "NDBI",
            IndexKind::Ndmi => "NDMI",
            IndexKind::Nbr => "NBR",
            IndexKind::Savi => "SAVI",
            IndexKind::Evi => "EVI",
        }
    }
    pub fn formula(self) -> &'static str {
        match self {
            IndexKind::Ndvi => "(nir − red) / (nir + red)",
            IndexKind::Ndwi => "(green − nir) / (green + nir)",
            IndexKind::Mndwi => "(green − swir1) / (green + swir1)",
            IndexKind::Ndbi => "(swir1 − nir) / (swir1 + nir)",
            IndexKind::Ndmi => "(nir − swir1) / (nir + swir1)",
            IndexKind::Nbr => "(nir − swir2) / (nir + swir2)",
            IndexKind::Savi => "1.5 · (nir − red) / (nir + red + 0.5)",
            IndexKind::Evi => "2.5 · (nir − red) / (nir + 6 red − 7.5 blue + 1)",
        }
    }
    /// Value from reflectances in `roles()` order; None on a zero denominator.
    pub fn value(self, v: &[f64]) -> Option<f64> {
        let (num, den) = match self {
            IndexKind::Savi => (1.5 * (v[0] - v[1]), v[0] + v[1] + 0.5),
            IndexKind::Evi => (2.5 * (v[0] - v[1]), v[0] + 6.0 * v[1] - 7.5 * v[2] + 1.0),
            _ => (v[0] - v[1], v[0] + v[1]),
        };
        (den != 0.0).then(|| num / den)
    }
}

/// Parameters shared by the index, cloud mask, surface temperature and time series tools.
#[derive(Debug, Clone, Default)]
pub struct Spectral {
    pub sensor: Option<sensor::Sensor>,
    pub bands: BTreeMap<String, String>,
    pub cloud_mask: bool,
    pub qa_classes: Option<Vec<u16>>,
}

/// An index evaluator bound to one scene placed on a target grid.
pub struct IndexOn<'a> {
    kind: IndexKind,
    on: OnGrid<'a>,
    qa: Option<(OnGrid<'a>, usize)>,
    rule: sensor::QaRule,
    bands: Vec<(usize, (f64, f64))>,
    pub sensor: sensor::Sensor,
    pub masked: u64,
    pub divide_by_zero: u64,
    pub qa_desc: Option<String>,
    pub band_desc: Vec<String>,
}

impl<'a> IndexOn<'a> {
    pub fn new(
        kind: IndexKind,
        r: &'a Raster,
        qa_r: Option<&'a Raster>,
        p: &Spectral,
        target: &Grid,
        o: &Options,
        scratch: &Path,
    ) -> R<Self> {
        let s = p.sensor.unwrap_or_else(|| sensor::detect(r));
        let mut bands = Vec::new();
        let mut band_desc = Vec::new();
        for role in kind.roles() {
            let b = sensor::role(r, s, role, p.bands.get(*role).map(String::as_str))?;
            bands.push((b, sensor::scale_offset(r, b, o.scaling, false)?));
            band_desc.push(format!("{role} = {}", label_of(r, b)));
        }
        let on = OnGrid::new(r, target, o.resampling, false, scratch, "options.resampling")?;
        let qa = if p.cloud_mask {
            let (src, band) = match qa_r {
                Some(q) => {
                    let qs = p.sensor.unwrap_or_else(|| sensor::detect(q));
                    let b = sensor::qa_band(q, qs).unwrap_or(1);
                    (q, b)
                }
                None => {
                    let b = sensor::qa_band(r, s).ok_or_else(|| {
                        JobError::new(
                            "invalid_input",
                            format!("{} has no quality band (SCL or QA_PIXEL) to mask clouds with", r.label),
                        )
                        .action(
                            "Add the scene's quality layer as the quality input, or turn cloud masking off.",
                        )
                    })?;
                    (r, b)
                }
            };
            Some((OnGrid::new(src, target, None, true, scratch, "options.resampling")?, band))
        } else {
            None
        };
        let rule = sensor::QaRule::for_sensor(s, p.qa_classes.as_deref());
        let qa_desc = qa.as_ref().map(|_| rule.describe());
        Ok(Self { kind, on, qa, rule, bands, sensor: s, masked: 0, divide_by_zero: 0, qa_desc, band_desc })
    }

    /// Index values of target rows; NaN for NoData, masked and zero-denominator pixels.
    pub fn strip(&mut self, row0: usize, rows: usize, w: usize) -> R<Vec<f64>> {
        let vals: Vec<Vec<f64>> = self
            .bands
            .iter()
            .map(|(b, so)| read_scaled(&self.on, *b, *so, row0, rows, w))
            .collect::<R<_>>()?;
        let qa = match &self.qa {
            Some((q, b)) => Some(q.read(*b, row0, rows, w, true)?),
            None => None,
        };
        let mut out = vec![f64::NAN; rows * w];
        let mut px = vec![0.0; vals.len()];
        for (i, o) in out.iter_mut().enumerate() {
            if let Some(q) = &qa
                && self.rule.masked(q[i])
            {
                if vals.iter().all(|v| v[i].is_finite()) {
                    self.masked += 1;
                }
                continue;
            }
            let mut ok = true;
            for (k, v) in vals.iter().enumerate() {
                px[k] = v[i];
                ok &= v[i].is_finite();
            }
            if !ok {
                continue;
            }
            match self.kind.value(&px) {
                Some(x) => *o = x,
                None => self.divide_by_zero += 1,
            }
        }
        Ok(out)
    }
}

pub fn index(
    input: &LayerFile,
    qa: Option<&LayerFile>,
    kind: IndexKind,
    p: &Spectral,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let r = Raster::open(input)?;
    let qr = qa.map(Raster::open).transpose()?;
    let target = target_grid(&r.grid, o.aoi)?;
    let mut ix = IndexOn::new(kind, &r, qr.as_ref(), p, &target, o, &ctx.scratch.clone())?;
    let mut w = RasterWriter::create(out, &target, &[kind.name().to_string()], OutType::Float)?;
    for (row0, rows) in strips(&target, ctx, &format!("computing {}", kind.name())) {
        let v = ix.strip(row0, rows, target.width)?;
        w.write(1, row0, rows, &v)?;
        ctx.step((row0 + rows) as u64)?;
    }
    w.band_meta(1, 1.0, 0.0, kind.name())?;
    w.meta("SOLVOR_PRODUCT", kind.name())?;
    w.meta("SOLVOR_IMAGERY_BASED", "yes")?;
    let mut stats = Map::new();
    put(&mut stats, "index", json!(kind.name()));
    put(&mut stats, "formula", json!(kind.formula()));
    put(&mut stats, "sensor", json!(ix.sensor.label()));
    put(&mut stats, "bandMapping", json!(ix.band_desc));
    put(&mut stats, "cloudMask", json!(ix.qa_desc));
    put(&mut stats, "maskedPixels", json!(ix.masked));
    put(&mut stats, "divideByZero", json!(ix.divide_by_zero));
    put(&mut stats, "unit", json!(kind.name()));
    put(&mut stats, "imageryBased", json!(true));
    put(
        &mut stats,
        "label",
        json!(format!(
            "{} from {} imagery{}: an imagery-based indicator, not a ground measurement",
            kind.name(),
            ix.sensor.label(),
            if ix.qa_desc.is_some() { ", cloud-masked" } else { ", not cloud-masked" }
        )),
    );
    w.finish(stats, vec![])
}

// ------------------------------------------------------------------ cloud mask, bands

pub fn cloud_mask(
    input: &LayerFile,
    qa: Option<&LayerFile>,
    p: &Spectral,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let r = Raster::open(input)?;
    let qr = qa.map(Raster::open).transpose()?;
    let target = target_grid(&r.grid, o.aoi)?;
    let s = p.sensor.unwrap_or_else(|| sensor::detect(&r));
    let (qsrc, qband) = match &qr {
        Some(q) => (q, sensor::qa_band(q, s).unwrap_or(1)),
        None => (
            &r,
            sensor::qa_band(&r, s).ok_or_else(|| {
                JobError::new("invalid_input", format!("{} has no quality band (SCL or QA_PIXEL)", r.label))
                    .action("Add the scene's quality layer as the quality input.")
            })?,
        ),
    };
    let rule = sensor::QaRule::for_sensor(s, p.qa_classes.as_deref());
    let on = OnGrid::new(&r, &target, None, true, &ctx.scratch.clone(), "options.resampling")?;
    let qon = OnGrid::new(qsrc, &target, None, true, &ctx.scratch.clone(), "options.resampling")?;
    let b1 = &r.bands[0];
    let nd = b1.nodata.unwrap_or_else(|| default_nodata(b1.data_type));
    let names: Vec<String> = r.bands.iter().map(|b| b.name.clone()).collect();
    let mut w = RasterWriter::create(out, &target, &names, OutType::Keep(b1.data_type, nd))?;
    let mut masked = 0u64;
    let same_file = qr.is_none();
    for (row0, rows) in strips(&target, ctx, "masking clouds") {
        let q = qon.read(qband, row0, rows, target.width, true)?;
        for b in &r.bands {
            let mut v = on.read(b.index, row0, rows, target.width, true)?;
            let is_qa = same_file && b.index == qband;
            if !is_qa {
                for (i, x) in v.iter_mut().enumerate() {
                    if rule.masked(q[i]) && x.is_finite() {
                        *x = f64::NAN;
                        if b.index == 1 {
                            masked += 1;
                        }
                    }
                }
            }
            w.write(b.index, row0, rows, &v)?;
        }
        ctx.step((row0 + rows) as u64)?;
    }
    for b in &r.bands {
        w.band_meta(b.index, b.scale, b.offset, &b.unit)?;
    }
    let mut stats = Map::new();
    put(&mut stats, "cloudMask", json!(rule.describe()));
    put(&mut stats, "maskedPixels", json!(masked));
    put(&mut stats, "sensor", json!(s.label()));
    w.finish(stats, vec![])
}

pub fn bands(input: &LayerFile, sel: &[String], o: &Options, out: &Path, ctx: &mut Ctx) -> R<RunOutput> {
    let r = Raster::open(input)?;
    if sel.is_empty() {
        return Err(JobError::new("invalid_input", "choose at least one band"));
    }
    let idx: Vec<usize> = sel.iter().map(|s| r.band(s)).collect::<R<_>>()?;
    let first = &r.bands[idx[0] - 1];
    if idx.iter().any(|i| r.bands[i - 1].data_type != first.data_type) {
        return Err(JobError::new(
            "invalid_input",
            "the chosen bands have different data types; use the raster calculator",
        ));
    }
    let target = target_grid(&r.grid, o.aoi)?;
    let on = OnGrid::new(&r, &target, None, false, &ctx.scratch.clone(), "options.resampling")?;
    let nd = first.nodata.unwrap_or_else(|| default_nodata(first.data_type));
    let names: Vec<String> = idx.iter().map(|i| r.bands[i - 1].name.clone()).collect();
    let mut w = RasterWriter::create(out, &target, &names, OutType::Keep(first.data_type, nd))?;
    for (row0, rows) in strips(&target, ctx, "copying bands") {
        for (k, b) in idx.iter().enumerate() {
            let v = on.read(*b, row0, rows, target.width, true)?;
            w.write(k + 1, row0, rows, &v)?;
        }
        ctx.step((row0 + rows) as u64)?;
    }
    for (k, b) in idx.iter().enumerate() {
        let bi = &r.bands[b - 1];
        w.band_meta(k + 1, bi.scale, bi.offset, &bi.unit)?;
    }
    let mut stats = Map::new();
    put(&mut stats, "bands", json!(names));
    w.finish(stats, vec![])
}

// ------------------------------------------------------------------ resample, mosaic, clip

pub fn resample(
    input: &LayerFile,
    cell_size: Option<f64>,
    crs: Option<&str>,
    method: Option<Resampling>,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let r = Raster::open(input)?;
    let method = method.or(o.resampling).ok_or_else(|| {
        JobError::choice("options.resampling", "choose how to resample the raster", &Resampling::CHOICES)
    })?;
    if cell_size.is_some_and(|c| !(c.is_finite() && c > 0.0)) {
        return Err(JobError::new("invalid_input", "the cell size must be a positive number"));
    }
    if cell_size.is_none() && crs.is_none() {
        return Err(JobError::new("invalid_input", "give a new cell size, a new CRS, or both"));
    }
    std::fs::create_dir_all(out).map_err(err)?;
    let path = out.join("result.tif");
    let _ = std::fs::remove_file(&path);
    let mut args: Vec<String> =
        ["-of", "GTiff", "-co", "TILED=YES", "-co", "COMPRESS=DEFLATE", "-co", "BIGTIFF=IF_SAFER", "-q"]
            .map(String::from)
            .to_vec();
    args.extend(["-r".into(), method.gdal().into()]);
    if let Some(c) = crs {
        args.extend(["-t_srs".into(), c.into()]);
    }
    if let Some(c) = cell_size {
        args.extend(["-tr".into(), c.to_string(), c.to_string(), "-tap".into()]);
    }
    if let Some(a) = o.aoi {
        args.extend([
            "-te".into(),
            a[0].to_string(),
            a[1].to_string(),
            a[2].to_string(),
            a[3].to_string(),
            "-te_srs".into(),
            "EPSG:4326".into(),
        ]);
    }
    ctx.stage("resampling", None);
    drop(warp(&[&r.ds], &path, &args)?);
    ctx.check()?;
    let mut stats = Map::new();
    put(&mut stats, "method", json!(method));
    put(&mut stats, "sourceGrid", r.grid.to_json());
    describe(&path, stats, vec![], ctx)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum MosaicMethod {
    /// The first input with a valid value wins.
    #[default]
    First,
    Last,
    Min,
    Max,
    Mean,
}

pub fn mosaic(
    inputs: &[&LayerFile],
    method: MosaicMethod,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if inputs.len() < 2 {
        return Err(JobError::new("invalid_input", "a mosaic needs at least two rasters"));
    }
    let rs: Vec<Raster> = inputs.iter().map(|f| Raster::open(f)).collect::<R<_>>()?;
    let base = &rs[0];
    let n = base.bands.len();
    if rs.iter().any(|r| r.bands.len() != n) {
        return Err(JobError::new("invalid_input", "the rasters have different numbers of bands"));
    }
    // Union of extents in the first raster's CRS, snapped to its pixel phase.
    let (rx, ry) = base.grid.res();
    let mut u = base.grid.extent();
    for r in &rs[1..] {
        let e = if super::same_crs(&r.grid.crs, &base.grid.crs) {
            r.grid.extent()
        } else {
            Transformer::new(&r.grid.crs, &base.grid.crs, None)
                .and_then(|t| t.bbox(r.grid.extent()))
                .map_err(err)?
        };
        u = [u[0].min(e[0]), u[1].min(e[1]), u[2].max(e[2]), u[3].max(e[3])];
    }
    let c0 = ((u[0] - base.grid.gt[0]) / rx).floor();
    let c1 = ((u[2] - base.grid.gt[0]) / rx).ceil();
    let r0 = ((u[3] - base.grid.gt[3]) / ry).floor();
    let r1 = ((u[1] - base.grid.gt[3]) / ry).ceil();
    let mut target = Grid {
        crs: base.grid.crs.clone(),
        gt: base.grid.gt,
        width: (c1 - c0) as usize,
        height: (r1 - r0) as usize,
    };
    target.gt[0] += c0 * rx;
    target.gt[3] += r0 * ry;
    let target = match o.aoi {
        Some(_) => target_grid(&target, o.aoi)?,
        None => target,
    };
    let scratch = ctx.scratch.clone();
    let ons: Vec<OnGrid> = rs
        .iter()
        .map(|r| OnGrid::new(r, &target, o.resampling, false, &scratch, "options.resampling"))
        .collect::<R<_>>()?;
    let same = rs.iter().all(|r| {
        r.bands
            .iter()
            .zip(&base.bands)
            .all(|(a, b)| a.data_type == b.data_type && a.scale == b.scale && a.offset == b.offset)
    });
    let keep = same
        && matches!(method, MosaicMethod::First | MosaicMethod::Last | MosaicMethod::Min | MosaicMethod::Max);
    let b1 = &base.bands[0];
    let ty = if keep {
        OutType::Keep(b1.data_type, b1.nodata.unwrap_or_else(|| default_nodata(b1.data_type)))
    } else {
        OutType::Float
    };
    let names: Vec<String> = base.bands.iter().map(|b| b.name.clone()).collect();
    let mut w = RasterWriter::create(out, &target, &names, ty)?;
    let mut overlap = 0u64;
    for (row0, rows) in strips(&target, ctx, "mosaicking") {
        for b in 1..=n {
            let layers: Vec<Vec<f64>> =
                ons.iter().map(|on| on.read(b, row0, rows, target.width, keep)).collect::<R<_>>()?;
            let mut v = vec![f64::NAN; rows * target.width];
            for (i, o) in v.iter_mut().enumerate() {
                let vals = layers.iter().map(|l| l[i]).filter(|x| x.is_finite());
                let k = vals.clone().count();
                if k > 1 && b == 1 {
                    overlap += 1;
                }
                *o = match method {
                    MosaicMethod::First => vals.clone().next().unwrap_or(f64::NAN),
                    MosaicMethod::Last => vals.clone().next_back().unwrap_or(f64::NAN),
                    MosaicMethod::Min => vals.clone().fold(f64::NAN, f64::min),
                    MosaicMethod::Max => vals.clone().fold(f64::NAN, f64::max),
                    MosaicMethod::Mean if k > 0 => vals.sum::<f64>() / k as f64,
                    MosaicMethod::Mean => f64::NAN,
                };
            }
            w.write(b, row0, rows, &v)?;
        }
        ctx.step((row0 + rows) as u64)?;
    }
    if keep {
        for b in &base.bands {
            w.band_meta(b.index, b.scale, b.offset, &b.unit)?;
        }
    }
    let mut stats = Map::new();
    put(&mut stats, "method", json!(method));
    put(&mut stats, "inputs", json!(rs.len()));
    put(&mut stats, "overlapPixels", json!(overlap));
    put(&mut stats, "resampled", json!(ons.iter().filter(|o| o.resampled.is_some()).count()));
    w.finish(stats, vec![])
}

// Tool parameters mirror the job spec one to one.
#[allow(clippy::too_many_arguments)]
pub fn clip(
    input: &LayerFile,
    clip: Option<&LayerFile>,
    bbox: Option<[f64; 4]>,
    crop: bool,
    invert: bool,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let r = Raster::open(input)?;
    if clip.is_none() && bbox.is_none() {
        return Err(JobError::new("invalid_input", "choose clip polygons or a box"));
    }
    let polys: Vec<Geometry> = match clip {
        Some(c) => polygons_in(c, &r.grid.crs, o.filters.get("clip").map(String::as_str), o, ctx)?
            .into_iter()
            .filter_map(|(f, _)| f.geom)
            .filter(|g| crate::geom::dim(g) == 2)
            .collect(),
        None => vec![],
    };
    if clip.is_some() && polys.is_empty() {
        return Err(JobError::new("invalid_input", "the clip layer has no polygons in the chosen area"));
    }
    let mut b = [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY];
    if let Some(bb) = bbox {
        let t = Transformer::new("EPSG:4326", &r.grid.crs, Some(bb)).and_then(|t| t.bbox(bb)).map_err(err)?;
        b = t;
    }
    if !polys.is_empty() {
        let mut pb = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for g in &polys {
            let e = g.envelope();
            pb = [pb[0].min(e.MinX), pb[1].min(e.MinY), pb[2].max(e.MaxX), pb[3].max(e.MaxY)];
        }
        b = [b[0].max(pb[0]), b[1].max(pb[1]), b[2].min(pb[2]), b[3].min(pb[3])];
        if bbox.is_none() {
            b = pb;
        }
    }
    let base = target_grid(&r.grid, o.aoi)?;
    let target = if crop && !invert {
        window_for(&base, b)
            .ok_or_else(|| JobError::new("invalid_input", "the clip area does not overlap the raster"))?
    } else {
        base
    };
    let mask = if polys.is_empty() {
        // Box only: everything in the cropped window is inside, except when not cropping.
        let mut m = vec![0u8; target.width * target.height];
        for row in 0..target.height {
            let y = target.gt[3] + (row as f64 + 0.5) * target.gt[5];
            for col in 0..target.width {
                let x = target.gt[0] + (col as f64 + 0.5) * target.gt[1];
                m[row * target.width + col] = (x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3]) as u8;
            }
        }
        m
    } else {
        mask_polygons(&target, &polys, false)?
    };
    let on = OnGrid::new(&r, &target, None, false, &ctx.scratch.clone(), "options.resampling")?;
    let b1 = &r.bands[0];
    let nd = b1.nodata.unwrap_or_else(|| default_nodata(b1.data_type));
    let names: Vec<String> = r.bands.iter().map(|b| b.name.clone()).collect();
    let mut w = RasterWriter::create(out, &target, &names, OutType::Keep(b1.data_type, nd))?;
    let mut outside = 0u64;
    for (row0, rows) in strips(&target, ctx, "clipping") {
        for band in &r.bands {
            let mut v = on.read(band.index, row0, rows, target.width, true)?;
            for (i, x) in v.iter_mut().enumerate() {
                let inside = mask[row0 * target.width + i] == 1;
                if inside == invert {
                    if band.index == 1 && x.is_finite() {
                        outside += 1;
                    }
                    *x = f64::NAN;
                }
            }
            w.write(band.index, row0, rows, &v)?;
        }
        ctx.step((row0 + rows) as u64)?;
    }
    for band in &r.bands {
        w.band_meta(band.index, band.scale, band.offset, &band.unit)?;
    }
    let mut stats = Map::new();
    put(&mut stats, "maskedPixels", json!(outside));
    put(&mut stats, "cropped", json!(crop && !invert));
    put(&mut stats, "rule", json!("pixel centre inside the polygon"));
    w.finish(stats, vec![])
}

// ------------------------------------------------------------------ reclassify, overlay, calc, change

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassRange {
    /// Inclusive lower bound (none: no lower bound).
    #[serde(default)]
    pub min: Option<f64>,
    /// Exclusive upper bound (none: no upper bound).
    #[serde(default)]
    pub max: Option<f64>,
    pub value: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Unmatched {
    #[default]
    Nodata,
    Keep,
}

pub fn reclassify_value(classes: &[ClassRange], unmatched: Unmatched, v: f64) -> Option<f64> {
    if !v.is_finite() {
        return None;
    }
    for c in classes {
        if c.min.is_none_or(|m| v >= m) && c.max.is_none_or(|m| v < m) {
            return Some(c.value);
        }
    }
    match unmatched {
        Unmatched::Keep => Some(v),
        Unmatched::Nodata => None,
    }
}

pub fn check_classes(classes: &[ClassRange]) -> R<()> {
    if classes.is_empty() {
        return Err(JobError::new("invalid_input", "add at least one class"));
    }
    for (i, a) in classes.iter().enumerate() {
        let (alo, ahi) = (a.min.unwrap_or(f64::NEG_INFINITY), a.max.unwrap_or(f64::INFINITY));
        if alo >= ahi {
            return Err(JobError::new("invalid_input", format!("class {} has an empty range", i + 1)));
        }
        for (j, b) in classes.iter().enumerate().skip(i + 1) {
            let (blo, bhi) = (b.min.unwrap_or(f64::NEG_INFINITY), b.max.unwrap_or(f64::INFINITY));
            if alo < bhi && blo < ahi {
                return Err(JobError::new(
                    "invalid_input",
                    format!("classes {} and {} overlap", i + 1, j + 1),
                )
                .action(
                    "Ranges include their lower bound and exclude their upper bound; make them disjoint.",
                ));
            }
        }
    }
    Ok(())
}

pub fn reclassify(
    input: &LayerFile,
    band: Option<&str>,
    classes: &[ClassRange],
    unmatched: Unmatched,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    check_classes(classes)?;
    let r = Raster::open(input)?;
    let b = band.map(|s| r.band(s)).transpose()?.unwrap_or(1);
    let target = target_grid(&r.grid, o.aoi)?;
    let on = OnGrid::new(&r, &target, None, false, &ctx.scratch.clone(), "options.resampling")?;
    let mut w = RasterWriter::create(out, &target, &["class".into()], OutType::Float)?;
    let mut counts = vec![0u64; classes.len()];
    let mut unmatched_n = 0u64;
    for (row0, rows) in strips(&target, ctx, "reclassifying") {
        let v = on.read(b, row0, rows, target.width, false)?;
        let mut o2 = vec![f64::NAN; v.len()];
        for (i, x) in v.iter().enumerate() {
            if !x.is_finite() {
                continue;
            }
            match classes.iter().position(|c| c.min.is_none_or(|m| *x >= m) && c.max.is_none_or(|m| *x < m)) {
                Some(k) => {
                    counts[k] += 1;
                    o2[i] = classes[k].value;
                }
                None => {
                    unmatched_n += 1;
                    if unmatched == Unmatched::Keep {
                        o2[i] = *x;
                    }
                }
            }
        }
        w.write(1, row0, rows, &o2)?;
        ctx.step((row0 + rows) as u64)?;
    }
    let mut stats = Map::new();
    put(&mut stats, "band", json!(label_of(&r, b)));
    put(&mut stats, "classCounts", json!(counts));
    put(&mut stats, "unmatched", json!(unmatched_n));
    put(&mut stats, "rule", json!("min ≤ value < max"));
    w.finish(stats, vec![])
}

pub fn weighted_overlay(
    inputs: &[&LayerFile],
    weights: &[f64],
    normalize: bool,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if inputs.is_empty() || inputs.len() != weights.len() {
        return Err(JobError::new("invalid_input", "give one weight per input"));
    }
    if weights.iter().any(|w| !w.is_finite()) {
        return Err(JobError::new("invalid_input", "weights must be numbers"));
    }
    let total: f64 = weights.iter().sum();
    if normalize && total == 0.0 {
        return Err(JobError::new("invalid_input", "the weights add up to zero; they cannot be normalised"));
    }
    let rs: Vec<Raster> = inputs.iter().map(|f| Raster::open(f)).collect::<R<_>>()?;
    let target = target_grid(&rs[0].grid, o.aoi)?;
    let scratch = ctx.scratch.clone();
    let ons: Vec<OnGrid> = rs
        .iter()
        .map(|r| OnGrid::new(r, &target, o.resampling, false, &scratch, "options.resampling"))
        .collect::<R<_>>()?;
    let mut w = RasterWriter::create(out, &target, &["weighted sum".into()], OutType::Float)?;
    let div = if normalize { total } else { 1.0 };
    for (row0, rows) in strips(&target, ctx, "weighting") {
        let layers: Vec<Vec<f64>> =
            ons.iter().map(|on| on.read(1, row0, rows, target.width, false)).collect::<R<_>>()?;
        let v: Vec<f64> = (0..rows * target.width)
            .map(|i| {
                let mut s = 0.0;
                for (k, l) in layers.iter().enumerate() {
                    if !l[i].is_finite() {
                        return f64::NAN;
                    }
                    s += weights[k] * l[i];
                }
                s / div
            })
            .collect();
        w.write(1, row0, rows, &v)?;
        ctx.step((row0 + rows) as u64)?;
    }
    let mut stats = Map::new();
    put(&mut stats, "weights", json!(weights));
    put(&mut stats, "normalized", json!(normalize));
    put(&mut stats, "rule", json!("NoData in any input gives NoData"));
    w.finish(stats, vec![])
}

pub fn raster_calc(
    inputs: &[&LayerFile],
    expression: &str,
    unit: Option<&str>,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    if inputs.is_empty() {
        return Err(JobError::new("invalid_input", "the calculator needs at least one raster"));
    }
    let node = calc::parse(expression, inputs.len())?;
    let mut vars = Vec::new();
    calc::variables(&node, &mut vars);
    let rs: Vec<Raster> = inputs.iter().map(|f| Raster::open(f)).collect::<R<_>>()?;
    let target = target_grid(&rs[0].grid, o.aoi)?;
    let scratch = ctx.scratch.clone();
    let ons: Vec<OnGrid> = rs
        .iter()
        .map(|r| OnGrid::new(r, &target, o.resampling, false, &scratch, "options.resampling"))
        .collect::<R<_>>()?;
    let bands: Vec<usize> = vars
        .iter()
        .map(|(k, b)| match b {
            Some(s) => rs[*k].band(s),
            None => Ok(1),
        })
        .collect::<R<_>>()?;
    let mut w = RasterWriter::create(out, &target, &["result".into()], OutType::Float)?;
    let mut counts = calc::Counts::default();
    for (row0, rows) in strips(&target, ctx, "calculating") {
        let cols: Vec<Vec<f64>> = vars
            .iter()
            .zip(&bands)
            .map(|((k, _), b)| ons[*k].read(*b, row0, rows, target.width, false))
            .collect::<R<_>>()?;
        let v: Vec<f64> = (0..rows * target.width)
            .map(|i| calc::eval(&node, &vars, &|j| cols[j][i], &mut counts))
            .collect();
        w.write(1, row0, rows, &v)?;
        ctx.step((row0 + rows) as u64)?;
    }
    if let Some(u) = unit {
        w.band_meta(1, 1.0, 0.0, u)?;
    }
    let mut stats = Map::new();
    put(&mut stats, "expression", json!(expression));
    put(&mut stats, "divideByZero", json!(counts.divide_by_zero));
    put(&mut stats, "outOfDomain", json!(counts.domain));
    put(&mut stats, "units", json!("physical values (band scale and offset applied)"));
    w.finish(stats, vec![])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeMethod {
    /// after − before
    Difference,
    /// after / before
    Ratio,
    /// (after − before) / |before| · 100
    Percent,
}

#[allow(clippy::too_many_arguments)]
pub fn change(
    before: &LayerFile,
    after: &LayerFile,
    band: Option<&str>,
    method: ChangeMethod,
    threshold: Option<f64>,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let rb = Raster::open(before)?;
    let ra = Raster::open(after)?;
    let bb = band.map(|s| rb.band(s)).transpose()?.unwrap_or(1);
    let ba = band.map(|s| ra.band(s)).transpose()?.unwrap_or(1);
    let target = target_grid(&rb.grid, o.aoi)?;
    let scratch = ctx.scratch.clone();
    let ob = OnGrid::new(&rb, &target, o.resampling, false, &scratch, "options.resampling")?;
    let oa = OnGrid::new(&ra, &target, o.resampling, false, &scratch, "options.resampling")?;
    let mut names = vec!["change".to_string()];
    if threshold.is_some() {
        names.push("class".into());
    }
    let mut w = RasterWriter::create(out, &target, &names, OutType::Float)?;
    let (mut inc, mut dec, mut same, mut div0, mut gaps) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut sum = 0.0;
    for (row0, rows) in strips(&target, ctx, "comparing dates") {
        let x = ob.read(bb, row0, rows, target.width, false)?;
        let y = oa.read(ba, row0, rows, target.width, false)?;
        let mut d = vec![f64::NAN; x.len()];
        let mut c = vec![f64::NAN; x.len()];
        for i in 0..x.len() {
            if !(x[i].is_finite() && y[i].is_finite()) {
                if x[i].is_finite() != y[i].is_finite() {
                    gaps += 1;
                }
                continue;
            }
            let diff = y[i] - x[i];
            d[i] = match method {
                ChangeMethod::Difference => diff,
                ChangeMethod::Ratio | ChangeMethod::Percent if x[i] == 0.0 => {
                    div0 += 1;
                    f64::NAN
                }
                ChangeMethod::Ratio => y[i] / x[i],
                ChangeMethod::Percent => diff / x[i].abs() * 100.0,
            };
            if d[i].is_finite() {
                sum += diff;
            }
            if let Some(t) = threshold {
                let k = if diff >= t {
                    inc += 1;
                    1.0
                } else if diff <= -t {
                    dec += 1;
                    -1.0
                } else {
                    same += 1;
                    0.0
                };
                c[i] = k;
            }
        }
        w.write(1, row0, rows, &d)?;
        if threshold.is_some() {
            w.write(2, row0, rows, &c)?;
        }
        ctx.step((row0 + rows) as u64)?;
    }
    let valid = w.valid[0];
    let mut stats = Map::new();
    put(&mut stats, "method", json!(method));
    put(&mut stats, "meanDifference", json!(if valid > 0 { sum / valid as f64 } else { f64::NAN }));
    put(&mut stats, "comparedPixels", json!(valid));
    put(&mut stats, "gapPixels", json!(gaps));
    put(&mut stats, "divideByZero", json!(div0));
    if let Some(t) = threshold {
        put(&mut stats, "threshold", json!(t));
        put(&mut stats, "increased", json!(inc));
        put(&mut stats, "decreased", json!(dec));
        put(&mut stats, "unchanged", json!(same));
    }
    put(&mut stats, "resampled", json!(oa.resampled.is_some() || ob.resampled.is_some()));
    w.finish(stats, vec![])
}

// ------------------------------------------------------------------ surface temperature

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TempUnit {
    #[default]
    Kelvin,
    Celsius,
    Fahrenheit,
}

impl TempUnit {
    pub fn from_kelvin(self, k: f64) -> f64 {
        match self {
            TempUnit::Kelvin => k,
            TempUnit::Celsius => k - 273.15,
            TempUnit::Fahrenheit => (k - 273.15) * 9.0 / 5.0 + 32.0,
        }
    }
    pub fn symbol(self) -> &'static str {
        match self {
            TempUnit::Kelvin => "K",
            TempUnit::Celsius => "°C",
            TempUnit::Fahrenheit => "°F",
        }
    }
}

/// Plausible land surface temperatures (K); values outside are treated as invalid.
pub const LST_RANGE_K: (f64, f64) = (150.0, 380.0);

pub fn surface_temperature(
    input: &LayerFile,
    qa: Option<&LayerFile>,
    unit: TempUnit,
    p: &Spectral,
    o: &Options,
    out: &Path,
    ctx: &mut Ctx,
) -> R<RunOutput> {
    let r = Raster::open(input)?;
    let qr = qa.map(Raster::open).transpose()?;
    let s = p.sensor.unwrap_or(sensor::Sensor::Landsat);
    let tb = sensor::role(&r, s, "thermal", p.bands.get("thermal").map(String::as_str))?;
    let so = sensor::scale_offset(&r, tb, o.scaling, true)?;
    let target = target_grid(&r.grid, o.aoi)?;
    let scratch = ctx.scratch.clone();
    let on = OnGrid::new(&r, &target, None, false, &scratch, "options.resampling")?;
    let rule = sensor::QaRule::for_sensor(sensor::Sensor::Landsat, p.qa_classes.as_deref());
    let qa_on = if p.cloud_mask {
        let (src, b) = match &qr {
            Some(q) => (q, sensor::qa_band(q, sensor::Sensor::Landsat).unwrap_or(1)),
            None => (
                &r,
                sensor::qa_band(&r, sensor::Sensor::Landsat).ok_or_else(|| {
                    JobError::new(
                        "invalid_input",
                        format!("{} has no QA_PIXEL band to mask clouds with", r.label),
                    )
                    .action("Add the scene's QA_PIXEL layer as the quality input, or turn cloud masking off.")
                })?,
            ),
        };
        Some((OnGrid::new(src, &target, None, true, &scratch, "options.resampling")?, b))
    } else {
        None
    };
    let mut w = RasterWriter::create(
        out,
        &target,
        &[format!("surface temperature ({})", unit.symbol())],
        OutType::Float,
    )?;
    let (mut masked, mut out_of_range) = (0u64, 0u64);
    for (row0, rows) in strips(&target, ctx, "computing surface temperature") {
        let raw = on.read(tb, row0, rows, target.width, true)?;
        let q = match &qa_on {
            Some((q, b)) => Some(q.read(*b, row0, rows, target.width, true)?),
            None => None,
        };
        let v: Vec<f64> = raw
            .iter()
            .enumerate()
            .map(|(i, x)| {
                if !x.is_finite() {
                    return f64::NAN;
                }
                if let Some(q) = &q
                    && rule.masked(q[i])
                {
                    masked += 1;
                    return f64::NAN;
                }
                let k = x * so.0 + so.1;
                if !(LST_RANGE_K.0..=LST_RANGE_K.1).contains(&k) {
                    out_of_range += 1;
                    return f64::NAN;
                }
                unit.from_kelvin(k)
            })
            .collect();
        w.write(1, row0, rows, &v)?;
        ctx.step((row0 + rows) as u64)?;
    }
    w.band_meta(1, 1.0, 0.0, unit.symbol())?;
    w.meta("SOLVOR_PRODUCT", "surface temperature")?;
    w.meta("SOLVOR_IMAGERY_BASED", "yes")?;
    let mut stats = Map::new();
    put(&mut stats, "thermalBand", json!(label_of(&r, tb)));
    put(&mut stats, "scale", json!(so.0));
    put(&mut stats, "offset", json!(so.1));
    put(&mut stats, "unit", json!(unit.symbol()));
    put(&mut stats, "cloudMask", json!(qa_on.as_ref().map(|_| rule.describe())));
    put(&mut stats, "maskedPixels", json!(masked));
    put(&mut stats, "outOfRange", json!(out_of_range));
    put(&mut stats, "validRangeK", json!([LST_RANGE_K.0, LST_RANGE_K.1]));
    put(&mut stats, "imageryBased", json!(true));
    put(
        &mut stats,
        "label",
        json!(
            "Land surface temperature from Landsat Collection 2 Level-2 (satellite-derived skin temperature, not air temperature)"
        ),
    );
    w.finish(stats, vec![])
}

/// Keep `NODATA` referenced for documentation links.
pub const RESULT_NODATA: f64 = NODATA;
/// Warp arguments used by tools that resample onto a known grid.
pub fn on_grid_args(g: &Grid, m: Resampling) -> Vec<String> {
    grid_args(g, m)
}
