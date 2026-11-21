//! ING-04..06 against the local fixture server (tests/services/fixture_server.py): WMS GetMap,
//! WFS paging and axis order, OGC API next links, REST conditional refresh, STAC search and
//! the same query on packaged records, remote COG windows with verified ranges, tile sources,
//! and readable recovery for unsupported services, formats and CRS.

use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
};

use chrono::{Duration, Utc};
use serde_json::json;
use solvor_workspace_data::{
    blobs::Blobs,
    import::{ImportOptions, import},
    net::{self, NetPolicy},
    query,
    services::{self, ogcapi, rest, stac, tiles, wfs, wms},
    store::{FeatureStore, gpkg::GpkgStore},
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
    let dir = std::env::temp_dir().join(format!("solvor-svc-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&dir).unwrap();
    (GpkgStore::open(dir.join("data.gpkg")).unwrap(), Blobs::new(dir.join("blobs")), dir)
}

#[test]
fn services_end_to_end() {
    let Some(s) = server() else {
        eprintln!("python fixture server unavailable; skipping");
        return;
    };
    let p = NetPolicy::default();
    let (st, blobs, _dir) = store("all");

    // WMS: capabilities, a tiled GetMap source, and a readable refusal for a non-Mercator layer.
    let caps = wms::capabilities(&format!("{}/wms", s.base), &p).unwrap();
    assert_eq!(caps.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), vec!["dem", "rd_only"]);
    assert_eq!(caps.layers[0].title, "Firenze elevation & relief");
    let src = wms::layer_source(&caps, "dem", None, &format!("{}/wms", s.base)).unwrap();
    assert!(
        src["tiles"][0].as_str().unwrap().contains("CRS=EPSG%3A3857")
            && src["tiles"][0].as_str().unwrap().ends_with("BBOX={bbox-epsg-3857}")
    );
    wms::check_getmap(&src, &p).unwrap();
    let err = wms::layer_source(&caps, "rd_only", None, "x").unwrap_err().to_string();
    assert!(err.contains("Web Mercator") && err.contains("EPSG:28992"), "{err}");

    // WFS paging: 2 500 features in 3 pages of 1 000, complete ids, lon/lat order.
    let pts = wfs::snapshot(&st, &format!("{}/wfs", s.base), "solvor:points", None, None, &p).unwrap();
    assert_eq!(pts.feature_count, 2500);
    let d = &pts.lineage[0].detail;
    assert_eq!(
        (d["pages"].clone(), d["complete"].clone(), d["axisOrder"].clone()),
        (json!(3), json!(true), json!("lon/lat"))
    );
    // A provider returning lat/lon is detected and swapped.
    let ll = wfs::snapshot(&st, &format!("{}/wfs", s.base), "solvor:latlon", None, None, &p).unwrap();
    assert_eq!(ll.lineage[0].detail["axisOrder"], json!("lat/lon (swapped to lon/lat)"));
    let b = ll.bbox.unwrap();
    assert!((4.32..4.39).contains(&b[0]) && (51.98..52.05).contains(&b[1]), "{b:?}");
    let err = wfs::snapshot(&st, &format!("{}/wfs-gml", s.base), "solvor:points", None, None, &p)
        .unwrap_err()
        .to_string();
    assert!(err.contains("no GeoJSON output"), "{err}");

    // OGC API: the server caps limit at 500, the adapter falls back to 100 and follows next links.
    let oa = ogcapi::snapshot(
        &st,
        &format!("{}/ogcapi", s.base),
        "points",
        None,
        Some([4.33, 51.99, 4.3495, 52.0095]),
        &p,
    )
    .unwrap();
    let d = &oa.lineage[0].detail;
    assert_eq!(d["pageSize"], json!(100));
    assert_eq!(d["complete"], json!(true));
    assert_eq!(oa.feature_count as u64, d["numberMatched"].as_u64().unwrap());
    assert_eq!(d["uniqueIds"], d["received"]);

    // REST: mapping preview, snapshot, conditional refresh, upstream change, failure keeps data.
    let pv = rest::preview(&format!("{}/rest/stations", s.base), &p).unwrap();
    assert_eq!(
        (pv.mapping.items_path.as_str(), pv.mapping.lat_field.as_deref(), pv.mapping.id_field.as_deref()),
        ("data.items", Some("lat"), Some("station_id"))
    );
    let r = rest::snapshot(
        &st,
        &format!("{}/rest/stations", s.base),
        pv.mapping.clone(),
        Some("Stations".into()),
        &p,
    )
    .unwrap();
    assert_eq!(r.feature_count, 3);
    let t1 = Utc::now() + Duration::seconds(40);
    let o = services::refresh(&st, &r.id, &p, t1).unwrap();
    assert_eq!(o.status, "not_modified");
    let limited = services::refresh(&st, &r.id, &p, t1 + Duration::seconds(5)).unwrap();
    assert_eq!(limited.status, "rate_limited");
    let changed = json!({"items": [
        {"station_id": "NL01", "name": "Delft", "lat": 52.0116, "lon": 4.3571, "temp": 14.0},
        {"station_id": "NL04", "name": "Leiden", "lat": 52.1601, "lon": 4.4970, "temp": 9.9, "wind": 4},
    ]});
    net::post_json(&format!("{}/_admin/rest", s.base), &changed, &p).unwrap();
    let o = services::refresh(&st, &r.id, &p, t1 + Duration::seconds(60)).unwrap();
    assert_eq!(
        (o.status.as_str(), o.dataset.feature_count, o.dataset.revision > r.revision),
        ("updated", 2, true)
    );
    assert!(o.dataset.field("wind").is_some(), "new upstream property becomes a field");
    // A broken upstream: the refresh fails readably and the verified revision stays.
    let mut broken = st.get(&r.id).unwrap();
    let mut srcdef = services::source_of(&broken).unwrap();
    srcdef.url = format!("{}/rest/broken", s.base);
    broken.source = serde_json::to_value(&srcdef).unwrap();
    st.update_record(&broken).unwrap();
    let f = services::refresh(&st, &r.id, &p, t1 + Duration::seconds(120)).unwrap();
    assert_eq!(f.status, "failed");
    assert!(f.message.contains("HTTP 500") && f.message.contains("last verified data"), "{}", f.message);
    assert_eq!(f.dataset.revision, o.dataset.revision);
    assert_eq!(services::source_of(&f.dataset).unwrap().refresh.last_status.as_deref(), Some("failed"));

    // STAC: bounds + date search, stored as footprints; the same query offline gives the same ids.
    let q = stac::StacQuery {
        bbox: Some([11.2, 43.7, 11.4, 43.9]),
        datetime: Some("2025-01-01T00:00:00Z/2025-12-31T23:59:59Z".into()),
        collections: vec![],
        max_items: Some(50),
        max_cloud: None,
    };
    let (items, _) = stac::search(&format!("{}/stac", s.base), &q, &p).unwrap();
    let mut online: Vec<String> = items.iter().map(|i| i["id"].as_str().unwrap().to_string()).collect();
    online.sort();
    assert_eq!(
        online,
        vec![
            "S2A_T32TPP_20250613T101730_L2A",
            "S2A_T32TPP_20250822T101635_L2A",
            "S2C_T32TPP_20250919T101514_L2A"
        ]
    );
    // EO-01: the cloud limit goes to the server as CQL2 and is enforced on the items too.
    let clear = stac::StacQuery { max_cloud: Some(10.0), ..q.clone() };
    let (items, _) = stac::search(&format!("{}/stac", s.base), &clear, &p).unwrap();
    let ids: Vec<&str> = items.iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["S2A_T32TPP_20250613T101730_L2A", "S2C_T32TPP_20250919T101514_L2A"]);
    // Acquisition details, sensor and asset links survive as footprint properties.
    let f = stac::footprint(&items[0]);
    assert_eq!(f["properties"]["datetime"], "2025-06-13T10:18:57Z");
    assert_eq!(f["properties"]["instruments"], "msi");
    assert_eq!(f["properties"]["tile"], "MGRS-32TPP");
    let assets: serde_json::Value =
        serde_json::from_str(f["properties"]["assets"].as_str().unwrap()).unwrap();
    assert!(assets["bands"]["href"].as_str().unwrap().ends_with("/files/s2_firenze_2025-06-13.tif"));
    assert_eq!(assets["bands"]["account"], false);
    assert_eq!(assets["product"]["account"], true, "s3:// assets need an account");
    let fp = stac::snapshot(
        &st,
        &format!("{}/stac", s.base),
        stac::StacQuery { bbox: None, datetime: None, ..q.clone() },
        None,
        &p,
    )
    .unwrap();
    assert_eq!(fp.feature_count, 5);
    let sel = query::select(&st, &fp, &stac::packaged_query(q.bbox, q.datetime.as_deref()).unwrap()).unwrap();
    let feats = query::features(&st, &fp, &sel.ids).unwrap();
    let mut offline: Vec<String> =
        feats.iter().map(|f| f.props["item_id"].as_str().unwrap().to_string()).collect();
    offline.sort();
    assert_eq!(offline, online, "packaged records answer the same bounds/date query");
    // Offline lookup with the cloud limit (no network) gives the same items as the online search.
    let off =
        solvor_workspace_data::eo::offline_search(&st, &fp.id, q.bbox, q.datetime.as_deref(), Some(10.0))
            .unwrap();
    let off_ids: Vec<&str> = off["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["properties"]["item_id"].as_str().unwrap())
        .collect();
    assert_eq!(off_ids, ids, "offline lookup = online search, cloud filter included");

    // Remote COG: verified byte ranges, then only a window is read and stored.
    let cog = format!("{}/files/dem.tif", s.base);
    // `pixi run test` disables GDAL's HTTP reads to keep tests off the network; this read only
    // reaches the loopback fixture server, so re-enable it for this process.
    gdal::config::set_config_option("CPL_VSIL_CURL_ALLOWED_EXTENSIONS", ".tif").unwrap();
    gdal::config::set_config_option("GDAL_HTTP_TIMEOUT", "30").unwrap();
    if net::verify_ranges(&cog, &p).map(|r| r.supports_ranges).unwrap_or(false) {
        let key = format!("/vsicurl/{cog}|raster");
        let w = import(
            &st,
            &blobs,
            &ImportOptions { key, aoi: Some([11.25, 43.75, 11.30, 43.80]), ..Default::default() },
            false,
        )
        .unwrap();
        let ri = w.dataset.raster.unwrap();
        assert!(ri.width < 400 && ri.height < 400, "window only: {}x{}", ri.width, ri.height);
    }

    // Tiles: XYZ raster validated; an HTML "tile" is refused; remote PMTiles read by ranges.
    tiles::xyz_raster(&format!("{}/xyz/{{z}}/{{x}}/{{y}}.png", s.base), None, &p).unwrap();
    let err = tiles::xyz_raster(&format!("{}/xyz-bad/{{z}}/{{x}}/{{y}}.png", s.base), None, &p)
        .unwrap_err()
        .to_string();
    assert!(err.contains("instead of images"), "{err}");
    let pm = tiles::pmtiles_remote(&format!("{}/files/delft.pmtiles", s.base), &p).unwrap();
    assert_eq!(pm["kind"], json!("vectortiles"));
    assert_eq!((pm["minzoom"].clone(), pm["maxzoom"].clone()), (json!(12), json!(16)));

    // Hosted policy refuses private addresses.
    let err =
        wms::capabilities(&format!("{}/wms", s.base), &NetPolicy::hosted(false)).unwrap_err().to_string();
    assert!(err.contains("private or local network"), "{err}");
    // An unreachable service gives a readable error.
    let err = wms::capabilities("http://127.0.0.1:9/wms", &p).unwrap_err().to_string();
    assert!(err.contains("could not connect"), "{err}");
}
