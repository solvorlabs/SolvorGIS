//! EO-01 and TIME-02 against the local fixture server: adding a STAC scene's asset (clipped,
//! with acquisition time and provenance), weather observations with units, QC and UTC times,
//! forecast versus reanalysis labels, and the snapshot reopened and filtered by time offline.

use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
};

use solvor_workspace_data::{
    blobs::Blobs,
    eo,
    net::NetPolicy,
    query::{self, SelectRequest},
    store::{FeatureStore, gpkg::GpkgStore},
    time::Interval,
    weather,
};

struct Server {
    child: Child,
    base: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn server() -> Option<Server> {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/services/fixture_server.py");
    let py = std::env::var("SOLVOR_PYTHON").unwrap_or_else(|_| "python".into());
    let mut child = Command::new(py)
        .arg(script)
        .args(["--port", "0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .ok()?;
    let mut line = String::new();
    BufReader::new(child.stdout.take()?).read_line(&mut line).ok()?;
    let port = line.trim().strip_prefix("READY ")?.to_string();
    Some(Server { child, base: format!("http://127.0.0.1:{port}") })
}

fn store(tag: &str) -> (GpkgStore, Blobs, PathBuf) {
    let dir = std::env::temp_dir().join(format!("solvor-eo-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&dir).unwrap();
    (GpkgStore::open(dir.join("data.gpkg")).unwrap(), Blobs::new(dir.join("blobs")), dir)
}

#[test]
fn stac_asset_weather_and_time() {
    let Some(s) = server() else {
        eprintln!("python fixture server unavailable; skipping");
        return;
    };
    let p = NetPolicy::default();
    let (st, blobs, dir) = store("all");
    gdal::config::set_config_option("CPL_VSIL_CURL_ALLOWED_EXTENSIONS", ".tif").unwrap();
    gdal::config::set_config_option("GDAL_HTTP_TIMEOUT", "30").unwrap();

    // EO-01: add the "bands" asset of a found scene, clipped to an area, with its time.

    let item = serde_json::json!({"item_id": "S2A_T32TPP_20250613T101730_L2A", "datetime": "2025-06-13T10:18:57.589Z", "cloud_cover": 0.92, "platform": "sentinel-2a", "instruments": "msi", "tile": "MGRS-32TPP"});
    let rec = eo::materialize(
        &st,
        &blobs,
        &eo::MaterializeRequest {
            href: format!("{}/files/s2_firenze_2025-06-13.tif", s.base),
            item,
            asset: Some("bands".into()),
            aoi: Some([11.24, 43.762, 11.26, 43.775]),
            name: None,
        },
        &p,
    )
    .unwrap();
    let ri = rec.raster.as_ref().unwrap();
    assert!(ri.width < 288 && ri.height < 231, "clipped to the area: {}x{}", ri.width, ri.height);
    assert_eq!(ri.bands, 5);
    assert_eq!(ri.band_names, vec!["B02", "B03", "B04", "B08", "SCL"]);
    assert_eq!(ri.scale_offset[2], [0.0001, -0.1], "scale and offset survive the copy");
    let t = rec.time.as_ref().unwrap();
    assert_eq!((t.start.as_deref(), t.product.as_str()), (Some("2025-06-13T10:18:57Z"), "imagery"));
    let lin = &rec.lineage[0].detail;
    assert_eq!(lin["stacItem"], "S2A_T32TPP_20250613T101730_L2A");
    // A pixel value comes from the file: stored and physical.
    let v = eo::sample(&rec, &blobs, 11.25, 43.77).unwrap();
    let red = &v["bands"][2];
    assert!((red["value"].as_f64().unwrap() - (red["stored"].as_f64().unwrap() * 0.0001 - 0.1)).abs() < 1e-9);
    // An account-only asset is refused with a readable message, before any download.
    let e = eo::materialize(
        &st,
        &blobs,
        &eo::MaterializeRequest { href: "s3://eodata/x.SAFE".into(), ..Default::default() },
        &p,
    )
    .unwrap_err();
    assert!(e.to_string().contains("needs an account"), "{e}");

    // TIME-02: NOAA observations from the NCEI service (values as stored in tenths).
    let obs = weather::snapshot(
        &st,
        "ncei",
        &format!("{}/ncei", s.base),
        weather::WeatherQuery {
            stations: vec!["NLM00006260".into()],
            start: Some("2025-06-01".into()),
            end: Some("2025-06-30".into()),
            ..Default::default()
        },
        None,
        &p,
    )
    .unwrap();
    assert_eq!(obs.feature_count, 90, "30 days × TMAX, TMIN, PRCP");
    let ti = obs.time.clone().unwrap();
    assert_eq!(ti.product, "observation");
    assert_eq!(
        (ti.start.as_deref(), ti.end.as_deref()),
        (Some("2025-06-01T00:00:00Z"), Some("2025-07-01T00:00:00Z"))
    );
    for f in ["station", "element", "value", "unit", "raw_value", "time", "time_end", "qflag", "qc_ok"] {
        assert!(obs.field(f).is_some(), "field {f}");
    }
    // The same file imported offline gives the same rows and units (°C from tenths).
    let csv = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/small/observations/ghcnd_NLM00006260_2025-06.csv"),
    )
    .unwrap();
    let (file_rec, summary) = weather::import_ghcn(
        &st,
        &csv,
        &weather::Station {
            id: "NLM00006260".into(),
            name: Some("De Bilt".into()),
            lon: Some(5.1794),
            lat: Some(52.0989),
            elevation: None,
        },
        None,
        "ghcnd.csv",
    )
    .unwrap();
    assert_eq!(file_rec.feature_count, 90);
    assert_eq!(summary["failedQc"], 0);
    // Exact temporal filter: the first week, half-open (7 days × 3 elements).
    let week = Interval::new("2025-06-01", "2025-06-08").unwrap();
    let sel = query::select(
        &st,
        &file_rec,
        &SelectRequest { filter: Some(week.filter("time")), spatial: None, limit: None },
    )
    .unwrap();
    assert_eq!(sel.ids.len(), 21);
    let tmax = query::select(
        &st,
        &file_rec,
        &SelectRequest {
            filter: Some(format!("{} AND \"element\" = 'TMAX'", week.filter("time"))),
            spatial: None,
            limit: None,
        },
    )
    .unwrap();
    let feats = query::features(&st, &file_rec, &tmax.ids).unwrap();
    let first = feats.iter().find(|f| f.props["time"] == "2025-06-01T00:00:00Z").unwrap();
    assert_eq!((first.props["value"].as_f64(), first.props["unit"].as_str()), (Some(19.8), Some("°C")));

    // Forecast versus reanalysis: labelled as model output, never as observations.
    let fc = weather::snapshot(
        &st,
        "openmeteo",
        &format!("{}/openmeteo/forecast", s.base),
        weather::WeatherQuery {
            lon: Some(4.36),
            lat: Some(52.01),
            days: Some(2),
            product: Some("forecast".into()),
            ..Default::default()
        },
        None,
        &p,
    )
    .unwrap();
    let ft = fc.time.clone().unwrap();
    assert_eq!(ft.product, "forecast");
    assert!(ft.issued.is_some() && ft.label.as_deref().unwrap().contains("not observed"));
    assert_eq!(fc.feature_count, 2 * 24 * 2);
    let ra = weather::snapshot(
        &st,
        "openmeteo",
        &format!("{}/openmeteo/archive", s.base),
        weather::WeatherQuery {
            lon: Some(4.36),
            lat: Some(52.01),
            start: Some("2025-06-01".into()),
            end: Some("2025-06-02".into()),
            product: Some("reanalysis".into()),
            ..Default::default()
        },
        None,
        &p,
    )
    .unwrap();
    let rt = ra.time.clone().unwrap();
    assert_eq!(rt.product, "reanalysis");
    assert!(rt.label.as_deref().unwrap().contains("ERA5"));
    assert_eq!(ra.feature_count, 48 * 2 - 1, "the missing hour stays missing (a gap), not zero");

    // Offline snapshot reopen: a new store handle on the same file, filtered by time.
    drop(st);
    let st2 = GpkgStore::open(dir.join("data.gpkg")).unwrap();
    let again = st2.get(&obs.id).unwrap();
    assert_eq!(again.time, obs.time);
    let day = Interval::new("2025-06-15", "2025-06-16").unwrap();
    let sel = query::select(
        &st2,
        &again,
        &SelectRequest { filter: Some(day.filter("time")), spatial: None, limit: None },
    )
    .unwrap();
    assert_eq!(sel.ids.len(), 3);
}
