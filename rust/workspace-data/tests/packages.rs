//! OUT-05: package planning (exact tile sizes), build, interrupted + resumed download with
//! verification, install, offline data set, container round trip on a clean store,
//! deduplication across two packages, corruption repair. Uses the built Delft data set.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};

use serde_json::json;
use solvor_gis_engine::dataset::{DataSet, dev_dataset_root};
use solvor_workspace_data::{
    blobs::Blobs,
    net::NetPolicy,
    package::{self, PackageRequest, Packs},
    pmtiles,
};

fn dataset() -> Option<DataSet> {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = dev_dataset_root(&repo, "solvor-delft")?;
    Some(DataSet::open(root, false).unwrap().0)
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solvor-pkg-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Minimal HTTP/1.1 blob server with Range support; `throttle` stops serving after N bytes
/// per response (simulates a dropped connection).
fn serve(blobs: Blobs, throttle: Arc<AtomicU64>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    thread::spawn(move || {
        for s in l.incoming().flatten() {
            let blobs = blobs.clone();
            let throttle = throttle.clone();
            thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                let mut range: Option<u64> = None;
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = v.trim().trim_end_matches('-').parse().ok();
                    }
                }
                let sha = path.rsplit('/').next().unwrap();
                let mut s = s;
                let Ok(p) = blobs.path(sha) else { return };
                let Ok(data) = std::fs::read(p) else {
                    let _ = s.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    return;
                };
                let start = range.unwrap_or(0) as usize;
                let body = &data[start.min(data.len())..];
                let status = if range.is_some() { "206 Partial Content" } else { "200 OK" };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nConnection: close\r\n\r\n",
                    body.len(),
                    data.len().saturating_sub(1),
                    data.len()
                );
                let _ = s.write_all(head.as_bytes());
                let limit = throttle.load(Ordering::SeqCst) as usize;
                let n = if limit == 0 { body.len() } else { body.len().min(limit) };
                let _ = s.write_all(&body[..n]);
                // Dropping the socket early truncates the transfer.
            });
        }
    });
    format!("http://{addr}")
}

fn request(name: &str) -> PackageRequest {
    PackageRequest {
        name: name.into(),
        bbox: [4.350, 52.005, 4.365, 52.015],
        min_zoom: 12,
        max_zoom: 15,
        project: json!({"name": name, "dataSet": {"id": "solvor-delft", "version": "x"}}),
        user_layers: vec![],
        include_imagery: true,
        include_search: true,
        include_routing: true,
        include_population: true,
        basemap: None,
    }
}

#[test]
fn a_package_basemap_needs_a_connection() {
    let Some(ds) = dataset() else {
        eprintln!("data set not built; skipping");
        return;
    };
    let mut req = request("With basemap");
    req.basemap = Some(package::PackageBasemap {
        kind: "street".into(),
        provider: "openfreemap-liberty".into(),
        name: "Street basemap".into(),
        maxzoom: 14,
        style_url: Some("https://tiles.openfreemap.org/styles/liberty".into()),
        tiles: None,
        dem: None,
        limits: serde_json::from_value(
            serde_json::json!({"maxTiles": 3000, "maxBytes": 52428800, "parallel": 4}),
        )
        .unwrap(),
    });
    let server = Blobs::new(tmp("nonet").join("blobs"));
    let e = package::build(&ds, None, None, &server, &req).unwrap_err();
    assert!(format!("{e:#}").contains("needs a connection"), "{e:#}");
}

#[test]
fn plan_build_interrupt_resume_install_container_dedup() {
    let Some(ds) = dataset() else {
        eprintln!("data set not built; skipping");
        return;
    };
    // Planning: tile sizes are exact.
    let req = request("Delft centre");
    let est = package::estimate(&ds, None, &req).unwrap();
    assert!(est.tiles > 0);
    let server_root = tmp("server");
    let server = Blobs::new(server_root.join("blobs"));
    let m = package::build(&ds, None, None, &server, &req).unwrap();
    for e in est.entries.iter().filter(|e| e.exact && e.role.starts_with("tiles:")) {
        let got = m.entry(&e.path).unwrap();
        // The plan counts tile data; the archive adds header + directories (< 16 KiB).
        let mut rd = pmtiles::Reader::open(&server.path(&got.sha256).unwrap()).unwrap();
        assert_eq!(rd.header.data_length + 16_384, e.bytes, "{}: planned tile bytes are exact", e.path);
        assert!(rd.tile(15, 16_782, 10_788).is_ok());
    }
    assert!(m.entry("catalog.json").is_some() && m.entry("features/osm-delft.gpkg").is_some());

    // Download with an interruption: the first run is cut off, the second resumes from the part files.
    let client_root = tmp("client");
    let blobs = Blobs::new(client_root.join("blobs"));
    let throttle = Arc::new(AtomicU64::new(200_000));
    let base = serve(server.clone(), throttle.clone());
    let cancel = AtomicBool::new(false);
    let policy = NetPolicy::default();
    let first = package::download(&m, &base, &blobs, &policy, &cancel, &mut |_| {});
    // A truncated transfer fails verification; nothing incomplete is stored.
    assert!(first.is_err() || !first.as_ref().unwrap().complete);
    throttle.store(0, Ordering::SeqCst);
    // Interrupt by cancelling after the first progress event, then resume.
    let stop = AtomicBool::new(false);
    let mut events = 0;
    let partial = package::download(&m, &base, &blobs, &policy, &stop, &mut |_| {
        events += 1;
        if events == 3 {
            stop.store(true, Ordering::SeqCst);
        }
    })
    .unwrap();
    assert!(!partial.complete);
    let done = package::download(&m, &base, &blobs, &policy, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(done.complete);
    assert!(
        done.reused_bytes > 0 || done.resumed_from_bytes > 0,
        "the resumed run reused earlier bytes: {done:?}"
    );
    let packs = Packs::new(client_root.join("packs"), blobs.clone());
    packs.install(&m, &base, None).unwrap();
    // The installed package opens as a data set (offline) and answers exact queries.
    let pds = packs.dataset(&m.id).unwrap();
    assert_eq!(pds.trust, "package");
    let solvor_gis_engine::dataset::Resolved::Features { gpkg, layer } =
        pds.resolve("osm.buildings").unwrap()
    else {
        panic!()
    };
    let q = solvor_gis_engine::query::FeatureQuery {
        dataset_logical_id: "osm.buildings".into(),
        geometry: json!({"type": "Polygon", "coordinates": [[[4.3560, 52.0100], [4.3610, 52.0100], [4.3610, 52.0130], [4.3560, 52.0130], [4.3560, 52.0100]]]}),
        predicate: solvor_gis_engine::query::Predicate::Intersects,
        distance_m: None,
        limit: None,
    };
    let local = solvor_gis_engine::query::query(&gpkg, &layer, &q).unwrap();
    let solvor_gis_engine::dataset::Resolved::Features { gpkg: full, .. } =
        ds.resolve("osm.buildings").unwrap()
    else {
        panic!()
    };
    assert_eq!(
        local.ids,
        solvor_gis_engine::query::query(&full, &layer, &q).unwrap().ids,
        "package subset answers like the full data set inside its area"
    );

    // Container round trip onto a clean store.
    let file = client_root.join("delft.sgispack");
    package::write_container(&m, &blobs, &file).unwrap();
    let clean = Blobs::new(tmp("clean").join("blobs"));
    let m2 = package::read_container(&file, &clean).unwrap();
    assert_eq!(m2, m);
    for e in &m.entries {
        assert!(clean.verify(&e.sha256));
    }

    // A second package of the same area shares its files: disk use grows by less than its size.
    let (before, _) = blobs.usage();
    let m3 = package::build(&ds, None, None, &server, &request("Delft centre (copy)")).unwrap();
    package::download(&m3, &base, &blobs, &policy, &AtomicBool::new(false), &mut |_| {}).unwrap();
    packs.install(&m3, &base, None).unwrap();
    let (after, _) = blobs.usage();
    assert!(
        after - before < m3.total_bytes / 4,
        "dedup: {} new bytes for a {} byte package",
        after - before,
        m3.total_bytes
    );
    let usage = packs.usage();
    assert!(usage["logicalBytes"].as_u64().unwrap() > usage["storeBytes"].as_u64().unwrap());

    // Corruption repair: damage a blob, detect it, drop it, download again.
    solvor_gis_engine::query::close_all();
    let victim = &m.entries.iter().find(|e| e.role == "features").unwrap().sha256;
    let vp = blobs.path(victim).unwrap();
    let mut bytes = std::fs::read(&vp).unwrap();
    bytes[100] ^= 0xff;
    std::fs::write(&vp, bytes).unwrap();
    assert_eq!(packs.verify(&m.id).unwrap().len(), 1);
    packs.drop_corrupt(&m.id).unwrap();
    package::download(&m, &base, &blobs, &policy, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let bad = packs.verify(&m.id).unwrap();
    assert!(bad.is_empty(), "still corrupt: {bad:?}");
    let mut f = std::fs::File::open(blobs.path(victim).unwrap()).unwrap();
    let mut b = Vec::new();
    f.read_to_end(&mut b).unwrap();
}
