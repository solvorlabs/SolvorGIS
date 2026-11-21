//! Weather and climate data with explicit product labels (decision 0019).
//!
//! | Source | Product | Rows |
//! | --- | --- | --- |
//! | NOAA GHCN-Daily by-station CSV (file) | observation | one per station, day and element |
//! | NOAA NCEI Access Data Service (`daily-summaries`) | observation | same |
//! | Open-Meteo forecast API | forecast (model output, with retrieval time) | one per hour and variable |
//! | Open-Meteo archive API (ERA5) | reanalysis (modelled, not observed) | one per hour and variable |
//!
//! All rows share one long format: `station`, `name`, `element`, `value` (converted to the unit
//! in `unit`), `raw_value` (as reported), `time` / `time_end` (UTC interval, half-open),
//! `qflag` / `mflag` / `sflag` and `qc_ok`, and `product`. GHCN values are stored in tenths for
//! temperatures (°C), precipitation (mm) and wind (m/s); they are divided by ten here. A GHCN
//! day is the station's local observation day; it is kept as the UTC calendar day of the same
//! date, and the dataset label says so.

use std::io::Read;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    crs::CrsInfo,
    import::new_record,
    model::{DatasetKind, DatasetRecord, LineageStep, TimeInfo},
    net::{self, NetPolicy, Validators},
    services::{self, Fetch, SourceDef},
    store::FeatureStore,
    time,
};

/// (element, divisor, unit, description) of GHCN-Daily elements.
pub const GHCN_ELEMENTS: &[(&str, f64, &str, &str)] = &[
    ("TMAX", 10.0, "°C", "maximum temperature"),
    ("TMIN", 10.0, "°C", "minimum temperature"),
    ("TAVG", 10.0, "°C", "average temperature"),
    ("TOBS", 10.0, "°C", "temperature at observation time"),
    ("PRCP", 10.0, "mm", "precipitation"),
    ("SNOW", 1.0, "mm", "snowfall"),
    ("SNWD", 1.0, "mm", "snow depth"),
    ("AWND", 10.0, "m/s", "average wind speed"),
    ("WSF2", 10.0, "m/s", "fastest 2-minute wind speed"),
    ("WSF5", 10.0, "m/s", "fastest 5-second wind speed"),
    ("WDF2", 1.0, "°", "direction of fastest 2-minute wind"),
    ("WDF5", 1.0, "°", "direction of fastest 5-second wind"),
    ("EVAP", 10.0, "mm", "evaporation"),
    ("TSUN", 1.0, "min", "sunshine"),
    ("PSUN", 1.0, "%", "possible sunshine"),
    ("WESD", 10.0, "mm", "water equivalent of snow on the ground"),
];

/// GHCN-Daily quality flags (any non-blank flag means the value failed a check).
pub const GHCN_QFLAGS: &[(&str, &str)] = &[
    ("D", "failed duplicate check"),
    ("G", "failed gap check"),
    ("I", "failed internal consistency check"),
    ("K", "failed streak/frequent-value check"),
    ("L", "failed check on length of multiday period"),
    ("M", "failed mega-consistency check"),
    ("N", "failed naught check"),
    ("O", "failed climatological outlier check"),
    ("R", "failed lagged range check"),
    ("S", "failed spatial consistency check"),
    ("T", "failed temporal consistency check"),
    ("W", "temperature too warm for snow"),
    ("X", "failed bounds check"),
    ("Z", "flagged as a result of an official Datzilla investigation"),
];

pub fn element(e: &str) -> (f64, &'static str) {
    GHCN_ELEMENTS.iter().find(|x| x.0 == e).map(|x| (x.1, x.2)).unwrap_or((1.0, "as reported"))
}

/// A station position (EPSG:4326).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Station {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub lon: Option<f64>,
    pub lat: Option<f64>,
    #[serde(default)]
    pub elevation: Option<f64>,
}

/// One observation row of the long format.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub station: String,
    pub element: String,
    pub raw: f64,
    pub value: f64,
    pub unit: String,
    pub time: String,
    pub time_end: String,
    pub mflag: String,
    pub qflag: String,
    pub sflag: String,
    pub obs_time: String,
}

impl Row {
    pub fn qc_ok(&self) -> bool {
        self.qflag.trim().is_empty()
    }
}

fn day_interval(date: &str) -> Result<(String, String)> {
    let d = NaiveDate::parse_from_str(date.trim(), "%Y%m%d")
        .or_else(|_| NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d"))
        .with_context(|| format!("'{date}' is not a date"))?;
    let a = d.and_hms_opt(0, 0, 0).expect("midnight").and_utc();
    Ok((time::format(a), time::format(a + Duration::days(1))))
}

/// One GHCN value; `flags` are the measurement, quality and source flags and the observation time.
fn ghcn_row(station: &str, date: &str, el: &str, value: &str, flags: [&str; 4]) -> Result<Option<Row>> {
    let [m, q, s, t] = flags;
    let v = value.trim();
    if v.is_empty() || v == "-9999" {
        return Ok(None);
    }
    let raw: f64 = v.parse().with_context(|| format!("value '{v}' of {el} on {date} is not a number"))?;
    let (div, unit) = element(el);
    let (time, time_end) = day_interval(date)?;
    Ok(Some(Row {
        station: station.trim().into(),
        element: el.trim().into(),
        raw,
        value: raw / div,
        unit: unit.into(),
        time,
        time_end,
        mflag: m.trim().into(),
        qflag: q.trim().into(),
        sflag: s.trim().into(),
        obs_time: t.trim().into(),
    }))
}

/// Parse a GHCN-Daily by-station CSV (`ID,YYYYMMDD,ELEMENT,VALUE,M,Q,S,OBS-TIME`, with or
/// without a header line, optionally gzip-compressed).
pub fn parse_ghcn_csv(bytes: &[u8]) -> Result<Vec<Row>> {
    let text = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut s = String::new();
        flate2::read::GzDecoder::new(bytes).read_to_string(&mut s).context("decompress")?;
        s
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    let mut rows = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let c: Vec<&str> = l.split(',').collect();
        if n == 0
            && c.first().is_some_and(|x| x.eq_ignore_ascii_case("station") || x.eq_ignore_ascii_case("id"))
        {
            continue;
        }
        if c.len() < 4 {
            bail!("line {} is not a GHCN-Daily record (expected ID,DATE,ELEMENT,VALUE,…)", n + 1);
        }
        let g = |i: usize| c.get(i).copied().unwrap_or("");
        if let Some(r) = ghcn_row(g(0), g(1), g(2), g(3), [g(4), g(5), g(6), g(7)])
            .with_context(|| format!("line {}", n + 1))?
        {
            rows.push(r);
        }
    }
    if rows.is_empty() {
        bail!("the file has no GHCN-Daily observations");
    }
    Ok(rows)
}

/// Parse an NCEI Access Data Service `daily-summaries` JSON response (values as stored).
pub fn parse_ncei_json(v: &Value) -> Result<(Vec<Row>, Vec<Station>)> {
    let arr = v.as_array().ok_or_else(|| anyhow!("the NCEI service did not return a list of records"))?;
    let mut rows = Vec::new();
    let mut stations: Vec<Station> = Vec::new();
    for rec in arr {
        let o = rec.as_object().ok_or_else(|| anyhow!("unexpected NCEI record"))?;
        let st = o.get("STATION").and_then(Value::as_str).unwrap_or("").to_string();
        let date = o.get("DATE").and_then(Value::as_str).unwrap_or("");
        if !stations.iter().any(|s| s.id == st) {
            let num = |k: &str| o.get(k).and_then(Value::as_str).and_then(|s| s.trim().parse::<f64>().ok());
            stations.push(Station {
                id: st.clone(),
                name: o.get("NAME").and_then(Value::as_str).map(str::to_string),
                lon: num("LONGITUDE"),
                lat: num("LATITUDE"),
                elevation: num("ELEVATION"),
            });
        }
        for (k, val) in o {
            if k.ends_with("_ATTRIBUTES")
                || ["DATE", "STATION", "NAME", "LATITUDE", "LONGITUDE", "ELEVATION"].contains(&k.as_str())
            {
                continue;
            }
            let attrs = o.get(&format!("{k}_ATTRIBUTES")).and_then(Value::as_str).unwrap_or("");
            let a: Vec<&str> = attrs.split(',').collect();
            let g = |i: usize| a.get(i).copied().unwrap_or("");
            if let Some(r) = ghcn_row(&st, date, k, val.as_str().unwrap_or(""), [g(0), g(1), g(2), g(3)])? {
                rows.push(r);
            }
        }
    }
    rows.sort_by(|a, b| (&a.station, &a.time, &a.element).cmp(&(&b.station, &b.time, &b.element)));
    Ok((rows, stations))
}

/// Rows → GeoJSON features of the long format.
pub fn features(rows: &[Row], stations: &[Station], product: &str, source: &str) -> Vec<Value> {
    rows.iter()
        .map(|r| {
            let st = stations.iter().find(|s| s.id == r.station);
            let geometry = match st.and_then(|s| Some((s.lon?, s.lat?))) {
                Some((x, y)) => json!({"type": "Point", "coordinates": [x, y]}),
                None => Value::Null,
            };
            json!({
                "type": "Feature",
                "geometry": geometry,
                "properties": {
                    "station": r.station,
                    "name": st.and_then(|s| s.name.clone()),
                    "element": r.element,
                    "value": r.value,
                    "unit": r.unit,
                    "raw_value": r.raw,
                    "time": r.time,
                    "time_end": r.time_end,
                    "qflag": r.qflag,
                    "mflag": r.mflag,
                    "sflag": r.sflag,
                    "qc_ok": r.qc_ok(),
                    "obs_time": r.obs_time,
                    "product": product,
                    "source": source,
                }
            })
        })
        .collect()
}

/// Summary of rows for the import report.
pub fn summary(rows: &[Row]) -> Value {
    let mut by: std::collections::BTreeMap<String, (u64, u64, String)> = Default::default();
    for r in rows {
        let e = by.entry(r.element.clone()).or_insert((0, 0, r.unit.clone()));
        e.0 += 1;
        if !r.qc_ok() {
            e.1 += 1;
        }
    }
    let first = rows.iter().map(|r| r.time.clone()).min();
    let last = rows.iter().map(|r| r.time_end.clone()).max();
    json!({
        "rows": rows.len(),
        "failedQc": rows.iter().filter(|r| !r.qc_ok()).count(),
        "elements": by.iter().map(|(k, v)| json!({"element": k, "rows": v.0, "failedQc": v.1, "unit": v.2})).collect::<Vec<_>>(),
        "from": first,
        "to": last,
    })
}

pub fn observation_time(rows: &[Row]) -> TimeInfo {
    TimeInfo {
        start: rows.iter().map(|r| r.time.clone()).min(),
        end: rows.iter().map(|r| r.time_end.clone()).max(),
        field: Some("time".into()),
        end_field: Some("time_end".into()),
        product: "observation".into(),
        issued: None,
        label: Some(
            "Station observations (NOAA GHCN-Daily daily summaries; a day is the station's local observation day)".into(),
        ),
    }
}

fn wgs84() -> CrsInfo {
    CrsInfo {
        epsg: Some(4326),
        name: "WGS 84".into(),
        wkt: String::new(),
        method: "weather".into(),
        confidence: None,
    }
}

/// Import a GHCN-Daily file as a point dataset (the station position is needed to map it).
pub fn import_ghcn(
    store: &dyn FeatureStore,
    bytes: &[u8],
    station: &Station,
    name: Option<String>,
    file_name: &str,
) -> Result<(DatasetRecord, Value)> {
    let rows = parse_ghcn_csv(bytes)?;
    let mut st = station.clone();
    if st.id.is_empty() {
        st.id = rows[0].station.clone();
    }
    let feats = features(&rows, std::slice::from_ref(&st), "observation", "NOAA GHCN-Daily (file)");
    let parsed = services::parse_geojson_features(&feats, false)?;
    let mut rec = new_record(
        &name.unwrap_or_else(|| format!("{} observations", st.name.clone().unwrap_or(st.id.clone()))),
        DatasetKind::Vector,
        &wgs84(),
        parsed.fields.clone(),
    );
    rec.geometry_type = if st.lon.is_some() { "Point".into() } else { "None".into() };
    rec.time = Some(observation_time(&rows));
    let sum = summary(&rows);
    rec.lineage.push(LineageStep::new(
        "ingest",
        json!({"source": file_name, "format": "GHCN-Daily by-station CSV", "station": st, "summary": sum, "units": "converted from tenths where GHCN stores tenths"}),
    ));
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
    Ok((store.get(&rec.id)?, sum))
}

/// Parameters of a weather source (stored in the snapshot's source definition).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherQuery {
    /// ncei: station ids.
    #[serde(default)]
    pub stations: Vec<String>,
    /// ncei: element codes (default TMAX, TMIN, PRCP).
    #[serde(default)]
    pub elements: Vec<String>,
    /// ncei / reanalysis: first and last day (YYYY-MM-DD, inclusive).
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub end: Option<String>,
    /// open-meteo: position.
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub lat: Option<f64>,
    /// open-meteo: hourly variables (default temperature_2m, precipitation).
    #[serde(default)]
    pub variables: Vec<String>,
    /// open-meteo forecast: days ahead (1–16).
    #[serde(default)]
    pub days: Option<u32>,
    /// "forecast" | "reanalysis" (open-meteo).
    #[serde(default)]
    pub product: Option<String>,
}

fn ncei_url(base: &str, q: &WeatherQuery) -> Result<String> {
    if q.stations.is_empty() {
        bail!("choose at least one station id (e.g. NLM00006260)");
    }
    let (s, e) = (
        q.start.clone().ok_or_else(|| anyhow!("choose a start date"))?,
        q.end.clone().ok_or_else(|| anyhow!("choose an end date"))?,
    );
    let elements = if q.elements.is_empty() { "TMAX,TMIN,PRCP".to_string() } else { q.elements.join(",") };
    services::with_params(
        base,
        &[
            ("dataset", "daily-summaries".into()),
            ("stations", q.stations.join(",")),
            ("startDate", s),
            ("endDate", e),
            ("dataTypes", elements),
            ("includeAttributes", "true".into()),
            ("includeStationName", "true".into()),
            ("includeStationLocation", "1".into()),
            ("format", "json".into()),
        ],
    )
}

/// Open-Meteo hourly response → rows (variable as element, unit from `hourly_units`).
pub fn parse_open_meteo(v: &Value, product: &str) -> Result<(Vec<Row>, Station)> {
    let hourly = v
        .get("hourly")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("the response has no hourly data"))?;
    let units = v.get("hourly_units").and_then(Value::as_object).cloned().unwrap_or_default();
    let times: Vec<String> = hourly
        .get("time")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("the response has no times"))?
        .iter()
        .map(|t| time::normalize(t.as_str().unwrap_or("")))
        .collect::<Result<_>>()?;
    let id = format!(
        "{}:{:.4},{:.4}",
        if product == "forecast" { "forecast" } else { "era5" },
        v["longitude"].as_f64().unwrap_or(0.0),
        v["latitude"].as_f64().unwrap_or(0.0)
    );
    let mut rows = Vec::new();
    for (var, vals) in hourly {
        if var == "time" {
            continue;
        }
        let Some(arr) = vals.as_array() else { continue };
        let unit = units.get(var).and_then(Value::as_str).unwrap_or("as reported").to_string();
        for (t, x) in times.iter().zip(arr) {
            let Some(x) = x.as_f64() else { continue };
            let end = time::format(time::parse(t)? + Duration::hours(1));
            rows.push(Row {
                station: id.clone(),
                element: var.clone(),
                raw: x,
                value: x,
                unit: unit.clone(),
                time: t.clone(),
                time_end: end,
                mflag: String::new(),
                qflag: String::new(),
                sflag: String::new(),
                obs_time: String::new(),
            });
        }
    }
    let st = Station {
        id,
        name: Some(if product == "forecast" { "Forecast point".into() } else { "ERA5 grid point".into() }),
        lon: v["longitude"].as_f64(),
        lat: v["latitude"].as_f64(),
        elevation: v["elevation"].as_f64(),
    };
    Ok((rows, st))
}

fn open_meteo_url(base: &str, q: &WeatherQuery) -> Result<String> {
    let (lon, lat) = (
        q.lon.ok_or_else(|| anyhow!("choose a position"))?,
        q.lat.ok_or_else(|| anyhow!("choose a position"))?,
    );
    let vars = if q.variables.is_empty() {
        "temperature_2m,precipitation".to_string()
    } else {
        q.variables.join(",")
    };
    let mut p = vec![
        ("latitude", lat.to_string()),
        ("longitude", lon.to_string()),
        ("hourly", vars),
        ("timezone", "GMT".into()),
    ];
    if q.product.as_deref() == Some("reanalysis") {
        p.push(("start_date", q.start.clone().ok_or_else(|| anyhow!("choose a start date"))?));
        p.push(("end_date", q.end.clone().ok_or_else(|| anyhow!("choose an end date"))?));
    } else {
        p.push(("forecast_days", q.days.unwrap_or(7).clamp(1, 16).to_string()));
    }
    services::with_params(base, &p)
}

/// Fetch a weather source (used for snapshots and refresh).
pub fn fetch(src: &SourceDef, p: &NetPolicy) -> Result<Fetch> {
    let q: WeatherQuery = serde_json::from_value(Value::Object(src.params.clone())).unwrap_or_default();
    let (feats, detail) = match src.kind.as_str() {
        "ncei" => {
            let url = ncei_url(&src.url, &q)?;
            let (v, _) = net::get_json(&url, p)?;
            let (rows, stations) = parse_ncei_json(&v)?;
            if rows.is_empty() {
                bail!("the NCEI service returned no observations for these stations and dates");
            }
            let d = json!({"service": "NOAA NCEI Access Data Service", "dataset": "daily-summaries", "query": q, "summary": summary(&rows), "stations": stations});
            (features(&rows, &stations, "observation", "NOAA GHCN-Daily (NCEI)"), d)
        }
        "openmeteo" => {
            let product = if q.product.as_deref() == Some("reanalysis") { "reanalysis" } else { "forecast" };
            let url = open_meteo_url(&src.url, &q)?;
            let (v, _) = net::get_json(&url, p)?;
            if v.get("error").and_then(Value::as_bool) == Some(true) {
                bail!(
                    "the weather service refused the request: {}",
                    v["reason"].as_str().unwrap_or("unknown reason")
                );
            }
            let (rows, st) = parse_open_meteo(&v, product)?;
            let d = json!({
                "service": if product == "forecast" { "Open-Meteo forecast API" } else { "Open-Meteo archive API (ERA5 reanalysis)" },
                "query": q, "summary": summary(&rows), "retrieved": time::format(Utc::now()), "model": v.get("generationtime_ms").map(|_| "best match"),
            });
            (
                features(
                    &rows,
                    std::slice::from_ref(&st),
                    product,
                    if product == "forecast" { "Open-Meteo forecast" } else { "ERA5 (Open-Meteo archive)" },
                ),
                d,
            )
        }
        k => bail!("{k} is not a weather source"),
    };
    let parsed = services::parse_geojson_features(&feats, false)?;
    Ok(Fetch::Data { parsed, validators: Validators::default(), detail })
}

/// The time block of a weather snapshot.
pub fn time_of(kind: &str, q: &WeatherQuery, rows_from: Option<String>, rows_to: Option<String>) -> TimeInfo {
    let (product, label, issued) = match (kind, q.product.as_deref()) {
        ("ncei", _) => (
            "observation",
            "Station observations (NOAA GHCN-Daily via NCEI; quality flags kept per row)".to_string(),
            None,
        ),
        (_, Some("reanalysis")) => {
            ("reanalysis", "ERA5 reanalysis (modelled, not observed)".to_string(), None)
        }
        _ => {
            let now = time::format(Utc::now());
            ("forecast", format!("Forecast (model output retrieved {now}; not observed)"), Some(now))
        }
    };
    TimeInfo {
        start: rows_from,
        end: rows_to,
        field: Some("time".into()),
        end_field: Some("time_end".into()),
        product: product.into(),
        issued,
        label: Some(label),
    }
}

/// Create a weather snapshot from a service.
pub fn snapshot(
    store: &dyn FeatureStore,
    kind: &str,
    url: &str,
    q: WeatherQuery,
    name: Option<String>,
    p: &NetPolicy,
) -> Result<DatasetRecord> {
    let params: Map<String, Value> = serde_json::to_value(&q)?.as_object().cloned().unwrap_or_default();
    let src = SourceDef {
        kind: kind.into(),
        url: url.into(),
        params,
        refresh: Default::default(),
        read_only: true,
    };
    let Fetch::Data { parsed, detail, .. } = fetch(&src, p)? else { bail!("unexpected not-modified") };
    let from = detail["summary"]["from"].as_str().map(str::to_string);
    let to = detail["summary"]["to"].as_str().map(str::to_string);
    let default_name = match (kind, q.product.as_deref()) {
        ("ncei", _) => format!("Observations {}", q.stations.join(", ")),
        (_, Some("reanalysis")) => "ERA5 reanalysis".into(),
        _ => "Forecast".into(),
    };
    let mut rec = services::create_snapshot(
        store,
        &name.unwrap_or(default_name),
        parsed,
        src,
        LineageStep::new("snapshot", detail),
    )?;
    rec.time = Some(time_of(kind, &q, from, to));
    store.update_record(&rec)?;
    store.get(&rec.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghcn_units_qc_and_days() {
        let csv = b"station,date,element,value,mflag,qflag,sflag,obs_time\nNLM00006260,20250601,TMAX,198,,,E,\nNLM00006260,20250601,PRCP,23,,,E,0700\nNLM00006260,20250602,TMIN,-15,,O,E,\nNLM00006260,20250603,TMAX,-9999,,,E,\n";
        let rows = parse_ghcn_csv(csv).unwrap();
        assert_eq!(rows.len(), 3, "missing values (-9999) are skipped");
        assert_eq!(rows[0].value, 19.8);
        assert_eq!(rows[0].unit, "°C");
        assert_eq!(rows[1].value, 2.3);
        assert_eq!(rows[1].unit, "mm");
        assert_eq!(rows[1].obs_time, "0700");
        assert_eq!(rows[2].value, -1.5);
        assert!(!rows[2].qc_ok());
        assert_eq!(rows[0].time, "2025-06-01T00:00:00Z");
        assert_eq!(rows[0].time_end, "2025-06-02T00:00:00Z");
        let s = summary(&rows);
        assert_eq!(s["failedQc"], 1);
    }

    #[test]
    fn ncei_records() {
        let v: Value = serde_json::from_str(r#"[{"DATE":"2025-06-01","STATION":"NLM00006260","LONGITUDE":"5.1794","TMAX":"  198","TMAX_ATTRIBUTES":",,E","LATITUDE":"52.0989","NAME":"DE BILT, NL","PRCP":"    0","PRCP_ATTRIBUTES":",,E"}]"#).unwrap();
        let (rows, st) = parse_ncei_json(&v).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(st[0].lat, Some(52.0989));
        let t = rows.iter().find(|r| r.element == "TMAX").unwrap();
        assert_eq!((t.value, t.sflag.as_str()), (19.8, "E"));
    }

    #[test]
    fn open_meteo_hours() {
        let v: Value = serde_json::from_str(r#"{"latitude":52.0,"longitude":4.36,"hourly_units":{"time":"iso8601","temperature_2m":"°C"},"hourly":{"time":["2025-06-01T00:00","2025-06-01T01:00"],"temperature_2m":[12.5,null]}}"#).unwrap();
        let (rows, st) = parse_open_meteo(&v, "reanalysis").unwrap();
        assert_eq!(rows.len(), 1, "null values are gaps, not zeros");
        assert_eq!(rows[0].time, "2025-06-01T00:00:00Z");
        assert_eq!(rows[0].time_end, "2025-06-01T01:00:00Z");
        assert_eq!(st.lon, Some(4.36));
    }
}
