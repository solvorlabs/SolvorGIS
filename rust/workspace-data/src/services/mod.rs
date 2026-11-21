//! Network sources: tile/map services shown live (XYZ, vector tiles, WMS) and feature services
//! captured as **snapshots** (WFS, OGC API Features, REST JSON, STAC search results).
//!
//! A snapshot is a normal read-only dataset whose `source` holds the service definition and
//! the refresh state. Refresh state is recorded separately from the data: a failing upstream
//! records the error and keeps the last verified revision visible.

pub mod ogcapi;
pub mod rest;
pub mod stac;
pub mod tiles;
pub mod wfs;
pub mod wms;

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Duration, NaiveTime, Utc};
use gdal::vector::Geometry;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::{
    crs::CrsInfo,
    geom,
    import::{iso_wkb, new_record},
    model::{
        DatasetKind, DatasetRecord, FieldDef, FieldType, Issue, LineageStep, NewFeature, now,
        sanitize_field_names,
    },
    net::{NetPolicy, Validators},
    store::{FeatureStore, HistoryMode, Patch},
};

pub const MAX_SNAPSHOT_FEATURES: usize = 200_000;
/// Minimum time between two refresh attempts of one source.
pub const MIN_REFRESH_SECONDS: i64 = 30;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RefreshState {
    /// manual | interval | daily
    #[serde(default = "manual")]
    pub mode: String,
    pub interval_minutes: Option<u32>,
    /// "HH:MM" in the user's local time, with `utc_offset_minutes`.
    pub daily_at: Option<String>,
    #[serde(default)]
    pub utc_offset_minutes: i32,
    pub last_attempt: Option<String>,
    pub last_success: Option<String>,
    /// updated | not_modified | failed
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub validators: Validators,
    /// sha256 of the last accepted payload (detects unchanged data without validators).
    pub content_hash: Option<String>,
    pub verified_revision: Option<i64>,
}

fn manual() -> String {
    "manual".into()
}

fn parse_ts(s: &Option<String>) -> Option<DateTime<Utc>> {
    s.as_ref().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|d| d.with_timezone(&Utc))
}

impl RefreshState {
    pub fn validate(&self) -> Result<()> {
        match self.mode.as_str() {
            "manual" => Ok(()),
            "interval" => match self.interval_minutes {
                Some(m) if (1..=10_080).contains(&m) => Ok(()),
                _ => bail!("the refresh interval must be between 1 minute and 7 days"),
            },
            "daily" => {
                let t = self.daily_at.as_deref().unwrap_or("");
                NaiveTime::parse_from_str(t, "%H:%M")
                    .map(|_| ())
                    .map_err(|_| anyhow!("the daily refresh time must be HH:MM"))
            }
            m => bail!("unknown refresh mode {m}"),
        }
    }

    /// Whether a scheduled refresh is due at `now`.
    pub fn due(&self, now: DateTime<Utc>) -> bool {
        let last = parse_ts(&self.last_attempt);
        match self.mode.as_str() {
            "interval" => {
                let m = self.interval_minutes.unwrap_or(60) as i64;
                last.is_none_or(|l| now - l >= Duration::minutes(m))
            }
            "daily" => {
                let Some(t) =
                    self.daily_at.as_deref().and_then(|t| NaiveTime::parse_from_str(t, "%H:%M").ok())
                else {
                    return false;
                };
                let local_now = now + Duration::minutes(self.utc_offset_minutes as i64);
                let slot_local = local_now.date_naive().and_time(t).and_utc();
                let slot = slot_local - Duration::minutes(self.utc_offset_minutes as i64);
                now >= slot && last.is_none_or(|l| l < slot)
            }
            _ => false,
        }
    }

    pub fn retry_after(&self, now: DateTime<Utc>) -> Option<i64> {
        let last = parse_ts(&self.last_attempt)?;
        let left = MIN_REFRESH_SECONDS - (now - last).num_seconds();
        (left > 0).then_some(left)
    }
}

/// Service definition stored in `DatasetRecord.source`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceDef {
    /// wfs | ogcapi | rest | stac
    pub kind: String,
    pub url: String,
    #[serde(default)]
    pub params: Map<String, Value>,
    #[serde(default)]
    pub refresh: RefreshState,
    #[serde(default = "yes")]
    pub read_only: bool,
}

fn yes() -> bool {
    true
}

pub fn source_of(rec: &DatasetRecord) -> Result<SourceDef> {
    serde_json::from_value(rec.source.clone()).map_err(|_| anyhow!("{} is not a service layer", rec.name))
}

/// Features parsed from a service payload.
pub struct Parsed {
    pub fields: Vec<FieldDef>,
    /// Source property name → field name.
    pub names: BTreeMap<String, String>,
    pub features: Vec<NewFeature>,
    pub ids: Vec<String>,
    pub issues: Vec<Issue>,
    pub hash: String,
}

fn infer(values: &[&Value]) -> FieldType {
    let nn: Vec<&&Value> = values.iter().filter(|v| !v.is_null()).collect();
    if nn.is_empty() {
        return FieldType::Text;
    }
    if nn.iter().all(|v| v.is_boolean()) {
        FieldType::Boolean
    } else if nn.iter().all(|v| v.as_i64().is_some()) {
        FieldType::Integer
    } else if nn.iter().all(|v| v.is_number()) {
        FieldType::Real
    } else {
        FieldType::Text
    }
}

/// GeoJSON features (EPSG:4326) → fields and rows. `swap` swaps x/y (lat/lon providers).
pub fn parse_geojson_features(features: &[Value], swap: bool) -> Result<Parsed> {
    if features.len() > MAX_SNAPSHOT_FEATURES {
        bail!(
            "the service returned more than {MAX_SNAPSHOT_FEATURES} features; narrow the request with a bounding box"
        );
    }
    let mut keys: Vec<String> = Vec::new();
    for f in features {
        if let Some(p) = f.get("properties").and_then(Value::as_object) {
            for k in p.keys() {
                if !keys.contains(k) {
                    keys.push(k.clone());
                }
            }
        }
    }
    let mut all_keys = vec!["source_id".to_string()];
    all_keys.extend(keys.iter().cloned());
    let sanitized = sanitize_field_names(&all_keys);
    let mut names = BTreeMap::new();
    let mut fields = vec![FieldDef { name: sanitized[0].clone(), ty: FieldType::Text }];
    for (i, k) in keys.iter().enumerate() {
        let vals: Vec<&Value> = features
            .iter()
            .map(|f| f.get("properties").and_then(|p| p.get(k)).unwrap_or(&Value::Null))
            .collect();
        let ty = infer(&vals);
        fields.push(FieldDef { name: sanitized[i + 1].clone(), ty });
        names.insert(k.clone(), sanitized[i + 1].clone());
    }
    let mut out = Vec::with_capacity(features.len());
    let mut ids = Vec::with_capacity(features.len());
    let mut issues = Vec::new();
    let mut h = Sha256::new();
    for (n, f) in features.iter().enumerate() {
        let id = match f.get("id") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(x)) => x.to_string(),
            _ => String::new(),
        };
        let mut props = Map::new();
        props.insert(
            sanitized[0].clone(),
            if id.is_empty() { Value::Null } else { Value::String(id.clone()) },
        );
        if let Some(p) = f.get("properties").and_then(Value::as_object) {
            for (k, v) in p {
                let name = &names[k];
                let fd = fields.iter().find(|x| &x.name == name).expect("field");
                let v = match (fd.ty, v) {
                    (FieldType::Text, Value::Object(_) | Value::Array(_)) => Value::String(v.to_string()),
                    (FieldType::Text, Value::Number(x)) => Value::String(x.to_string()),
                    (FieldType::Text, Value::Bool(b)) => Value::String(b.to_string()),
                    _ => v.clone(),
                };
                props.insert(name.clone(), v);
            }
        }
        let wkb = match f.get("geometry") {
            Some(g) if !g.is_null() => match Geometry::from_geojson(&g.to_string()) {
                Ok(g) => {
                    let w = iso_wkb(&g)?;
                    Some(if swap {
                        geom::map_coords(&w, &mut |c| {
                            c.swap(0, 1);
                            Ok(())
                        })?
                    } else {
                        w
                    })
                }
                Err(_) => {
                    issues.push(Issue::warning(
                        Some(n as u64 + 1),
                        None,
                        "invalid geometry; kept without geometry",
                    ));
                    None
                }
            },
            _ => None,
        };
        h.update(f.to_string().as_bytes());
        ids.push(id);
        out.push(NewFeature { fid: None, wkb, props });
    }
    Ok(Parsed { fields, names, features: out, ids, issues, hash: hex::encode(h.finalize()) })
}

fn wgs84() -> CrsInfo {
    CrsInfo {
        epsg: Some(4326),
        name: "WGS 84".into(),
        wkt: String::new(),
        method: "service".into(),
        confidence: None,
    }
}

/// Create a read-only snapshot dataset from parsed features.
pub fn create_snapshot(
    store: &dyn FeatureStore,
    name: &str,
    parsed: Parsed,
    mut source: SourceDef,
    step: LineageStep,
) -> Result<DatasetRecord> {
    let mut rec = new_record(name, DatasetKind::Vector, &wgs84(), parsed.fields.clone());
    rec.geometry_type = geometry_type_of(&parsed.features);
    source.refresh.last_attempt = Some(now());
    source.refresh.last_success = Some(now());
    source.refresh.last_status = Some("updated".into());
    source.refresh.content_hash = Some(parsed.hash.clone());
    source.refresh.verified_revision = Some(1);
    rec.source = serde_json::to_value(&source)?;
    rec.lineage.push(step);
    store.create_table(&rec)?;
    let res = (|| -> Result<()> {
        for chunk in parsed.features.chunks(1000) {
            store.insert(&rec, chunk)?;
        }
        store.register(&rec)
    })();
    if let Err(e) = res {
        let _ = store.drop_dataset(&rec.id);
        return Err(e);
    }
    store.get(&rec.id)
}

fn geometry_type_of(feats: &[NewFeature]) -> String {
    let mut seen = std::collections::BTreeSet::new();
    for f in feats.iter().take(5000) {
        if let Some(w) = &f.wkb
            && let Ok(g) = Geometry::from_wkb(w)
        {
            seen.insert(g.geometry_name().to_ascii_uppercase());
        }
    }
    let core: std::collections::BTreeSet<String> =
        seen.iter().map(|t| t.trim_start_matches("MULTI").to_string()).collect();
    if core.len() == 1 {
        let c = core.into_iter().next().unwrap_or_default();
        let pretty = match c.as_str() {
            "POINT" => "Point",
            "LINESTRING" => "LineString",
            "POLYGON" => "Polygon",
            _ => "Geometry",
        };
        if seen.iter().any(|t| t.starts_with("MULTI")) && pretty != "Geometry" {
            format!("Multi{pretty}")
        } else {
            pretty.into()
        }
    } else {
        "Geometry".into()
    }
}

/// Replace a snapshot's rows with freshly fetched features (adds new properties as fields).
pub fn replace_snapshot(
    store: &dyn FeatureStore,
    rec: &DatasetRecord,
    parsed: Parsed,
    source: SourceDef,
    step: LineageStep,
) -> Result<DatasetRecord> {
    let missing: Vec<FieldDef> =
        parsed.fields.iter().filter(|f| rec.field(&f.name).is_none()).cloned().collect();
    let mut cur = rec.clone();
    if !missing.is_empty() {
        cur = store.apply(
            &rec.id,
            rec.revision,
            &Patch { add_fields: missing, ..Default::default() },
            HistoryMode::None,
            None,
        )?;
    }
    let mut next = cur.clone();
    let mut source = source;
    source.refresh.content_hash = Some(parsed.hash.clone());
    source.refresh.verified_revision = Some(cur.revision + 1);
    next.source = serde_json::to_value(&source)?;
    next.lineage.push(step);
    let feats: Vec<NewFeature> = parsed
        .features
        .into_iter()
        .map(|mut f| {
            for fd in &cur.fields {
                f.props.entry(fd.name.clone()).or_insert(Value::Null);
            }
            f
        })
        .collect();
    store.replace_all(&next, &feats)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshOutcome {
    /// updated | not_modified | failed | rate_limited
    pub status: String,
    pub message: String,
    pub dataset: DatasetRecord,
    pub retry_after_seconds: Option<i64>,
}

/// Refresh a snapshot now (rate-limited). Failures keep the last verified revision.
pub fn refresh(
    store: &dyn FeatureStore,
    id: &str,
    policy: &NetPolicy,
    now_ts: DateTime<Utc>,
) -> Result<RefreshOutcome> {
    let rec = store.get(id)?;
    let mut src = source_of(&rec)?;
    if let Some(wait) = src.refresh.retry_after(now_ts) {
        return Ok(RefreshOutcome {
            status: "rate_limited".into(),
            message: format!("{} was refreshed moments ago; try again in {wait} s", rec.name),
            dataset: rec,
            retry_after_seconds: Some(wait),
        });
    }
    src.refresh.last_attempt = Some(now_ts.format("%Y-%m-%dT%H:%M:%SZ").to_string());
    let fetched = match src.kind.as_str() {
        "rest" => rest::fetch(&src, policy),
        "wfs" => wfs::fetch(&src, policy),
        "ogcapi" => ogcapi::fetch(&src, policy),
        "stac" => stac::fetch(&src, policy),
        "ncei" | "openmeteo" => crate::weather::fetch(&src, policy),
        k => Err(anyhow!("{k} sources do not refresh")),
    };
    match fetched {
        Ok(Fetch::NotModified) => {
            src.refresh.last_status = Some("not_modified".into());
            src.refresh.last_error = None;
            src.refresh.last_success = src.refresh.last_attempt.clone();
            let mut r = rec.clone();
            r.source = serde_json::to_value(&src)?;
            store.update_record(&r)?;
            Ok(RefreshOutcome {
                status: "not_modified".into(),
                message: "no changes upstream".into(),
                dataset: store.get(id)?,
                retry_after_seconds: None,
            })
        }
        Ok(Fetch::Data { parsed, validators, detail }) => {
            src.refresh.validators = validators;
            src.refresh.last_error = None;
            src.refresh.last_success = src.refresh.last_attempt.clone();
            if src.refresh.content_hash.as_deref() == Some(parsed.hash.as_str()) {
                src.refresh.last_status = Some("not_modified".into());
                let mut r = rec.clone();
                r.source = serde_json::to_value(&src)?;
                store.update_record(&r)?;
                return Ok(RefreshOutcome {
                    status: "not_modified".into(),
                    message: "the data is unchanged".into(),
                    dataset: store.get(id)?,
                    retry_after_seconds: None,
                });
            }
            src.refresh.last_status = Some("updated".into());
            let n = parsed.features.len();
            let mut d = detail;
            d["features"] = json!(n);
            d["previousRevision"] = json!(rec.revision);
            let out = replace_snapshot(store, &rec, parsed, src, LineageStep::new("refresh", d))?;
            Ok(RefreshOutcome {
                status: "updated".into(),
                message: format!("{n} features"),
                dataset: out,
                retry_after_seconds: None,
            })
        }
        Err(e) => {
            src.refresh.last_status = Some("failed".into());
            src.refresh.last_error = Some(format!("{e:#}"));
            let mut r = rec.clone();
            r.source = serde_json::to_value(&src)?;
            store.update_record(&r)?;
            Ok(RefreshOutcome {
                status: "failed".into(),
                message: format!(
                    "refresh failed: {e:#}; showing the last verified data (revision {})",
                    rec.revision
                ),
                dataset: store.get(id)?,
                retry_after_seconds: None,
            })
        }
    }
}

/// Result of one conditional fetch; short-lived, so the size difference is harmless.
#[allow(clippy::large_enum_variant)]
pub enum Fetch {
    NotModified,
    Data { parsed: Parsed, validators: Validators, detail: Value },
}

/// Scheduled refresh: every due snapshot in the store.
pub fn refresh_due(
    store: &dyn FeatureStore,
    policy: &NetPolicy,
    now_ts: DateTime<Utc>,
) -> Result<Vec<RefreshOutcome>> {
    let mut out = Vec::new();
    for rec in store.list()? {
        if let Ok(src) = source_of(&rec)
            && src.refresh.due(now_ts)
            && src.refresh.retry_after(now_ts).is_none()
        {
            out.push(refresh(store, &rec.id, policy, now_ts)?);
        }
    }
    Ok(out)
}

/// Change the refresh schedule of a snapshot.
pub fn set_schedule(store: &dyn FeatureStore, id: &str, schedule: RefreshState) -> Result<DatasetRecord> {
    schedule.validate()?;
    let rec = store.get(id)?;
    let mut src = source_of(&rec)?;
    src.refresh.mode = schedule.mode;
    src.refresh.interval_minutes = schedule.interval_minutes;
    src.refresh.daily_at = schedule.daily_at;
    src.refresh.utc_offset_minutes = schedule.utc_offset_minutes;
    let mut r = rec;
    r.source = serde_json::to_value(&src)?;
    store.update_record(&r)?;
    store.get(id)
}

/// Append query parameters to a URL that may already have some.
pub fn with_params(base: &str, params: &[(&str, String)]) -> Result<String> {
    let mut u = url::Url::parse(base).map_err(|_| anyhow!("'{base}' is not a valid URL"))?;
    {
        let existing: Vec<(String, String)> =
            u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        let mut q = u.query_pairs_mut();
        q.clear();
        for (k, v) in existing {
            if !params.iter().any(|(p, _)| p.eq_ignore_ascii_case(&k)) {
                q.append_pair(&k, &v);
            }
        }
        for (k, v) in params {
            q.append_pair(k, v);
        }
    }
    Ok(u.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_and_rate_limits() {
        let t0 = DateTime::parse_from_rfc3339("2026-11-19T08:00:00Z").unwrap().with_timezone(&Utc);
        let mut s =
            RefreshState { mode: "interval".into(), interval_minutes: Some(15), ..Default::default() };
        assert!(s.due(t0));
        s.last_attempt = Some("2026-11-19T07:50:00Z".into());
        assert!(!s.due(t0));
        assert!(s.due(t0 + Duration::minutes(5)));
        s.last_attempt = Some("2026-11-19T07:59:50Z".into());
        assert_eq!(s.retry_after(t0), Some(20));
        let d = RefreshState {
            mode: "daily".into(),
            daily_at: Some("09:30".into()),
            utc_offset_minutes: 60,
            last_attempt: Some("2026-11-18T08:31:00Z".into()),
            ..Default::default()
        };
        assert!(!d.due(t0), "09:30 local = 08:30 UTC");
        assert!(d.due(t0 + Duration::minutes(31)));
        assert!(
            RefreshState { mode: "daily".into(), daily_at: Some("25:00".into()), ..Default::default() }
                .validate()
                .is_err()
        );
    }
}
