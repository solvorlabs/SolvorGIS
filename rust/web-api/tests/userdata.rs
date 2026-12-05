//! Hosted user-data API: upload + import, identical filters on hosted PostGIS and the desktop
//! GeoPackage store (EDIT-04 parity), edits with undo and stale-revision rejection, owner
//! isolation, upload-scope checks, export, and package build + token download with ranges.
//!
//!   SOLVOR_TEST_DATABASE_URL=postgres://solvor:solvor-dev@127.0.0.1:54329/solvor cargo test -p solvor-web-api --test userdata

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use solvor_gis_engine::dataset::{DataSet, dev_dataset_root};
use solvor_web_api::{AppState, Config, MIGRATOR, router};
use solvor_workspace_data::{
    blobs::Blobs,
    crs::parse_user_crs,
    import::{ImportOptions, import, new_record},
    model::{DatasetKind, FieldDef, FieldType, NewFeature},
    probe::probe,
    query::{self, SelectRequest, SpatialFilter, SpatialPredicate},
    store::{FeatureStore, PageRequest, gpkg::GpkgStore, pg::PgStore},
};
use sqlx::{Connection, Executor, PgConnection, PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;

struct H {
    app: Router,
    db: PgPool,
    admin_url: String,
    db_name: String,
    files: PathBuf,
}

impl Drop for H {
    fn drop(&mut self) {
        let (url, name) = (self.admin_url.clone(), self.db_name.clone());
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                if let Ok(mut c) = PgConnection::connect(&url).await {
                    let _ = c.execute(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)").as_str()).await;
                }
            })
        })
        .join()
        .ok();
        let _ = std::fs::remove_dir_all(&self.files);
    }
}

async fn harness() -> Option<H> {
    static NEXT_DATABASE: AtomicUsize = AtomicUsize::new(0);
    let admin_url = std::env::var("SOLVOR_TEST_DATABASE_URL").ok()?;
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = dev_dataset_root(&repo, "solvor-delft")?;
    let db_name = format!(
        "solvor_ud_{}_{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_millis(),
        NEXT_DATABASE.fetch_add(1, Ordering::Relaxed)
    );
    let mut admin = PgConnection::connect(&admin_url).await.unwrap();
    admin.execute(format!("CREATE DATABASE {db_name}").as_str()).await.unwrap();
    let url = format!("{}/{db_name}", admin_url.rsplit_once('/').unwrap().0);
    let db = PgPoolOptions::new().max_connections(8).connect(&url).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    let files = std::env::temp_dir().join(format!("solvor-files-{db_name}"));
    let config: Config = toml::from_str(&format!(
        "environment = \"development\"\n[api]\nbind = \"127.0.0.1:0\"\npublic_base_url = \"http://test.local\"\n[storage]\nobject_store = \"file://{}\"\ndatabase_url_env = \"UNUSED\"\n[services]\nallow_private_hosts = true\n",
        files.to_string_lossy().replace('\\', "/")
    ))
    .unwrap();
    let (ds, _) = DataSet::open(root, false).unwrap();
    Some(H {
        app: router(AppState::new(config, db.clone(), Arc::new(ds)).unwrap()),
        db,
        admin_url,
        db_name,
        files,
    })
}

struct R {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
    bytes: Vec<u8>,
}

async fn send(app: &Router, req: Request<Body>) -> R {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    R { status, headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), bytes }
}

async fn call(app: &Router, method: &str, uri: &str, cookie: &str, body: Option<Value>) -> R {
    let b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::COOKIE, cookie)
        .header("x-solvor-request", "1");
    let req = match body {
        Some(v) => {
            b.header(header::CONTENT_TYPE, "application/json").body(Body::from(v.to_string())).unwrap()
        }
        None => b.body(Body::empty()).unwrap(),
    };
    send(app, req).await
}

async fn register(app: &Router, email: &str) -> String {
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/register")
        .header("x-solvor-request", "1")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"email": email, "password": "correct horse battery"}).to_string()))
        .unwrap();
    let r = send(app, req).await;
    assert_eq!(r.status, StatusCode::CREATED);
    r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().split(';').next().unwrap().to_string()
}

async fn upload(app: &Router, cookie: &str, files: &[PathBuf]) -> R {
    let boundary = "solvorBOUNDARY7319";
    let mut body = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy();
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
        body.extend_from_slice(&std::fs::read(f).unwrap());
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/uploads")
        .header(header::COOKIE, cookie)
        .header("x-solvor-request", "1")
        .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap();
    send(app, req).await
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

fn example() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/contracts/examples/project.example.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hosted_staged_inserts_preserve_types_order_and_atomicity() {
    let Some(h) = harness().await else { return };
    let email = "staged@solvor.test";
    register(&h.app, email).await;
    let owner: String = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(email)
        .fetch_one(&h.db)
        .await
        .unwrap();
    let store = PgStore::new(h.db.clone(), tokio::runtime::Handle::current(), &owner, None);
    tokio::task::spawn_blocking(move || {
        let fields: Vec<_> = [
            ("quoted \"name\"", FieldType::Text),
            ("count", FieldType::Integer),
            ("measure", FieldType::Real),
            ("active", FieldType::Boolean),
            ("day", FieldType::Date),
            ("stamp", FieldType::DateTime),
        ].into_iter().map(|(name, ty)| FieldDef { name: name.into(), ty }).collect();
        let crs = parse_user_crs("EPSG:4326").unwrap();
        let reference = new_record("row inserts", DatasetKind::Vector, &crs, fields.clone());
        let staged = new_record("batch insert", DatasetKind::Vector, &crs, fields);
        store.create_table(&reference).unwrap();
        store.create_table(&staged).unwrap();

        let mut point = vec![1, 1, 0, 0, 0]; // Little-endian WKB Point.
        point.extend(4.0_f64.to_le_bytes());
        point.extend(52.0_f64.to_le_bytes());
        let row = |name: &str, wkb| NewFeature {
            fid: None,
            wkb,
            props: json!({"quoted \"name\"": name, "count": "13", "measure": "1.25", "active": "yes", "day": "2026-11-22", "stamp": "2026-11-22T10:00:00+01:00"}).as_object().unwrap().clone(),
        };
        let rows = [
            row("last alphabetically", Some(point)),
            NewFeature { fid: None, wkb: None, props: Default::default() },
            row("first alphabetically", None),
        ];
        let mut malformed = rows[2].clone();
        malformed.props.insert("stamp".into(), json!("not a timestamp"));
        assert!(store.insert_staged(&staged, &[rows[0].clone(), malformed]).is_err());
        assert_eq!(store.insert(&reference, &rows).unwrap(), vec![1, 2, 3]);
        store.insert_staged(&staged, &rows).unwrap();
        for rec in [&reference, &staged] { store.register(rec).unwrap(); }
        let req = PageRequest { limit: 10, ..Default::default() };
        assert_eq!(store.page(&staged, &req).unwrap().rows, store.page(&reference, &req).unwrap().rows);
    }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hosted_user_data_parity_editing_isolation_and_packages() {
    let Some(h) = harness().await else {
        eprintln!("SOLVOR_TEST_DATABASE_URL not set or data set missing; skipping");
        return;
    };
    let app = &h.app;
    let a = register(app, "ada@solvor.test").await;
    let b = register(app, "bob@solvor.test").await;
    let p = call(app, "POST", "/api/v1/projects", &a, Some(json!({"document": example()}))).await;
    assert_eq!(p.status, StatusCode::CREATED, "{:?}", p.body);
    let pid = p.body["id"].as_str().unwrap().to_string();

    // Upload + probe + import the Delft buildings.
    let up = upload(app, &a, &[fixtures().join("small/vector/delft.gpkg")]).await;
    assert_eq!(up.status, StatusCode::OK, "{:?}", up.body);
    let key = up.body["report"]["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["layer"] == "buildings")
        .unwrap()["key"]
        .as_str()
        .unwrap()
        .to_string();
    let upload_id = up.body["uploadId"].as_str().unwrap().to_string();
    let imp = call(
        app,
        "POST",
        &format!("/api/v1/projects/{pid}/datasets/import"),
        &a,
        Some(json!({"uploadId": upload_id, "key": key})),
    )
    .await;
    assert_eq!(imp.status, StatusCode::OK, "{:?}", imp.body);
    let hosted_id = imp.body["dataset"]["id"].as_str().unwrap().to_string();
    assert_eq!(imp.body["dataset"]["featureCount"], json!(5813));

    // A key outside the upload directory is refused.
    let esc = call(
        app,
        "POST",
        &format!("/api/v1/projects/{pid}/datasets/import"),
        &a,
        Some(json!({"uploadId": upload_id, "key": "C:/Windows/win.ini|x"})),
    )
    .await;
    assert_eq!(esc.status, StatusCode::BAD_REQUEST, "{:?}", esc.body);

    // EDIT-04: identical filters on PostGIS (hosted) and GeoPackage (desktop) give identical ids.
    let dir = h.files.join("local");
    std::fs::create_dir_all(&dir).unwrap();
    let local = GpkgStore::open(dir.join("data.gpkg")).unwrap();
    let rep = probe(&fixtures().join("small/vector/delft.gpkg"), &dir.join("scratch")).unwrap();
    let lk = rep.layers.iter().find(|l| l.layer == "buildings").unwrap().key.clone();
    let lrec = import(
        &local,
        &Blobs::new(dir.join("blobs")),
        &ImportOptions { key: lk, ..Default::default() },
        true,
    )
    .unwrap()
    .dataset;
    let text = lrec
        .fields
        .iter()
        .find(|f| f.ty == solvor_workspace_data::model::FieldType::Text)
        .unwrap()
        .name
        .clone();
    let poly = json!({"type": "Polygon", "coordinates": [[[4.355, 52.010], [4.362, 52.010], [4.362, 52.014], [4.355, 52.014], [4.355, 52.010]]]});
    let cases = [
        SelectRequest { filter: Some(format!("\"{text}\" IS NOT NULL")), spatial: None, limit: None },
        SelectRequest {
            filter: Some(format!("\"{text}\" LIKE '%e%' OR fid < 100")),
            spatial: None,
            limit: None,
        },
        SelectRequest {
            filter: None,
            spatial: Some(SpatialFilter {
                geometry: poly.clone(),
                predicate: SpatialPredicate::Intersects,
                distance_m: None,
            }),
            limit: None,
        },
        SelectRequest {
            filter: Some("fid % 2 = 0".into()),
            spatial: Some(SpatialFilter {
                geometry: poly.clone(),
                predicate: SpatialPredicate::Within,
                distance_m: None,
            }),
            limit: None,
        },
        SelectRequest {
            filter: None,
            spatial: Some(SpatialFilter {
                geometry: json!({"type": "Point", "coordinates": [4.3585, 52.0116]}),
                predicate: SpatialPredicate::Dwithin,
                distance_m: Some(120.0),
            }),
            limit: None,
        },
    ];
    for (i, c) in cases.iter().enumerate() {
        let l = query::select(&local, &lrec, c).unwrap().ids;
        let r = call(
            app,
            "POST",
            &format!("/api/v1/projects/{pid}/datasets/{hosted_id}/select"),
            &a,
            Some(serde_json::to_value(c).unwrap()),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        let hids: Vec<i64> = serde_json::from_value(r.body["ids"].clone()).unwrap();
        assert!(!l.is_empty(), "case {i} selects something");
        assert_eq!(hids, l, "case {i}: hosted PostGIS and desktop GeoPackage agree");
    }

    // Edit, conflict on a stale base, undo.
    let rev = imp.body["dataset"]["revision"].as_i64().unwrap();
    let e = call(app, "POST", &format!("/api/v1/projects/{pid}/datasets/{hosted_id}/edit"), &a, Some(json!({"baseRevision": rev, "op": "setValues", "changes": [{"fid": 1, "values": {text.clone(): "edited"}}]}))).await;
    assert_eq!(e.status, StatusCode::OK, "{:?}", e.body);
    let stale = call(
        app,
        "POST",
        &format!("/api/v1/projects/{pid}/datasets/{hosted_id}/edit"),
        &a,
        Some(json!({"baseRevision": rev, "op": "delete", "fids": [2]})),
    )
    .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    let u = call(
        app,
        "POST",
        &format!("/api/v1/projects/{pid}/datasets/{hosted_id}/undo"),
        &a,
        Some(json!({"baseRevision": rev + 1})),
    )
    .await;
    assert_eq!(u.status, StatusCode::OK, "{:?}", u.body);
    let t = call(
        app,
        "POST",
        &format!("/api/v1/projects/{pid}/datasets/{hosted_id}/table"),
        &a,
        Some(json!({"fids": [1]})),
    )
    .await;
    assert_ne!(t.body["rows"][0]["properties"][&text], json!("edited"));
    let hist =
        call(app, "GET", &format!("/api/v1/projects/{pid}/datasets/{hosted_id}/history"), &a, None).await;
    assert_eq!(hist.body[0]["state"], json!("undone"));

    // Owner isolation.
    let other = call(app, "GET", &format!("/api/v1/projects/{pid}/datasets"), &b, None).await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);

    // GeoJSON for the map and an export download.
    let gj = call(
        app,
        "GET",
        &format!("/api/v1/projects/{pid}/datasets/{hosted_id}/geojson?bbox=4.355,52.010,4.362,52.014"),
        &a,
        None,
    )
    .await;
    assert!(gj.body["features"].as_array().unwrap().len() > 10);
    let x = call(
        app,
        "POST",
        &format!("/api/v1/projects/{pid}/datasets/{hosted_id}/export"),
        &a,
        Some(json!({"format": "geojson"})),
    )
    .await;
    assert_eq!(x.status, StatusCode::OK);
    assert!(x.headers.get(header::CONTENT_DISPOSITION).unwrap().to_str().unwrap().contains(".geojson"));

    // Package: estimate, build, then download by token without signing in, with ranges.
    let req = json!({"name": "Delft centre", "bbox": [4.350, 52.005, 4.365, 52.015], "minZoom": 12, "maxZoom": 14, "project": example(), "userLayers": [hosted_id]});
    let est =
        call(app, "POST", &format!("/api/v1/projects/{pid}/packages/estimate"), &a, Some(req.clone())).await;
    assert_eq!(est.status, StatusCode::OK, "{:?}", est.body);
    assert!(est.body["tiles"].as_u64().unwrap() > 0);
    let pk = call(app, "POST", &format!("/api/v1/projects/{pid}/packages"), &a, Some(req)).await;
    assert_eq!(pk.status, StatusCode::OK, "{:?}", pk.body);
    let token = pk.body["token"].as_str().unwrap().to_string();
    let anon =
        send(app, Request::builder().uri(format!("/api/v1/packages/{token}")).body(Body::empty()).unwrap())
            .await;
    assert_eq!(anon.status, StatusCode::OK);
    let entry = anon.body["manifest"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["role"] == "user-layer")
        .unwrap()
        .clone();
    let sha = entry["sha256"].as_str().unwrap();
    let part = send(
        app,
        Request::builder()
            .uri(format!("/api/v1/packages/{token}/files/{sha}"))
            .header(header::RANGE, "bytes=100-199")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(part.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(part.bytes.len(), 100);
    let bogus = send(
        app,
        Request::builder()
            .uri(format!("/api/v1/packages/{token}/files/{}", "0".repeat(64)))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(bogus.status, StatusCode::NOT_FOUND);
    let _ = local.list();
}
