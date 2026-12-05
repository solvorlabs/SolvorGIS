//! Hosted API integration tests against a real PostGIS (skipped without one).
//!
//!   docker compose -f infra/docker-compose.dev.yml up -d
//!   SOLVOR_TEST_DATABASE_URL=postgres://solvor:solvor-dev@127.0.0.1:54329/solvor cargo test -p solvor-web-api
//!
//! Each run creates and drops its own database.

use std::{path::PathBuf, sync::Arc};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use solvor_gis_engine::{
    dataset::{DataSet, Resolved, dev_dataset_root},
    query::{self, FeatureQuery, Predicate},
};
use solvor_web_api::{AppState, Config, MIGRATOR, router};
use sqlx::{Connection, Executor, PgConnection, postgres::PgPoolOptions};
use tower::ServiceExt;

struct Harness {
    app: Router,
    dataset: Arc<DataSet>,
    admin_url: String,
    db_name: String,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let url = self.admin_url.clone();
        let name = self.db_name.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                if let Ok(mut c) = PgConnection::connect(&url).await {
                    let _ = c.execute(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)").as_str()).await;
                }
            });
        })
        .join()
        .ok();
    }
}

async fn harness() -> Option<Harness> {
    harness_with("").await
}

/// A harness whose config gets `extra` TOML appended (e.g. small quotas).
async fn harness_with(extra: &str) -> Option<Harness> {
    let admin_url = std::env::var("SOLVOR_TEST_DATABASE_URL").ok()?;
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = dev_dataset_root(&repo, "solvor-delft")?;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let db_name = format!("solvor_test_{}_{}_{n}", std::process::id(), chrono::Utc::now().timestamp_millis());
    let mut admin = PgConnection::connect(&admin_url).await.expect("connect admin db");
    admin.execute(format!("CREATE DATABASE {db_name}").as_str()).await.unwrap();
    let url = match admin_url.rsplit_once('/') {
        Some((base, _)) => format!("{base}/{db_name}"),
        None => panic!("bad url"),
    };
    let db = PgPoolOptions::new().max_connections(4).connect(&url).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    let (ds, _) = DataSet::open(root, false).unwrap();
    let dataset = Arc::new(ds);
    let config: Config = toml::from_str(
        (r#"environment = "development"
[api]
bind = "127.0.0.1:0"
public_base_url = "http://test.local"
[storage]
object_store = "memory"
database_url_env = "UNUSED"
"#
        .to_string()
            + extra)
            .as_str(),
    )
    .unwrap();
    let state = AppState::new(config, db, dataset.clone()).unwrap();
    Some(Harness { app: router(state), dataset, admin_url, db_name })
}

struct Resp {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
    bytes: Vec<u8>,
}

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
    csrf: bool,
) -> Resp {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if csrf {
        b = b.header("x-solvor-request", "1");
    }
    let req = match body {
        Some(v) => {
            b.header(header::CONTENT_TYPE, "application/json").body(Body::from(v.to_string())).unwrap()
        }
        None => b.body(Body::empty()).unwrap(),
    };
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Resp { status, headers, body, bytes }
}

async fn register(app: &Router, email: &str) -> String {
    let r = call(
        app,
        "POST",
        "/api/v1/auth/register",
        None,
        Some(json!({"email": email, "password": "correct horse battery"})),
        true,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let set = r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Lax"));
    set.split(';').next().unwrap().to_string()
}

fn example() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/contracts/examples/project.example.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[tokio::test]
async fn accounts_are_isolated_and_writes_are_revisioned() {
    let Some(h) = harness().await else {
        eprintln!("no test database; skipping");
        return;
    };
    let a = register(&h.app, "alice@example.com").await;
    let b = register(&h.app, "bob@example.com").await;
    let dup = call(
        &h.app,
        "POST",
        "/api/v1/auth/register",
        None,
        Some(json!({"email": "ALICE@example.com", "password": "another long password"})),
        true,
    )
    .await;
    assert_eq!(dup.status, StatusCode::CONFLICT);
    let bad = call(
        &h.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"email": "alice@example.com", "password": "wrong password!"})),
        true,
    )
    .await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);

    let created =
        call(&h.app, "POST", "/api/v1/projects", Some(&a), Some(json!({"document": example()})), true).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let id = created.body["id"].as_str().unwrap().to_string();
    assert_ne!(id, example()["id"]);

    // Anonymous, other account, missing CSRF header.
    assert_eq!(
        call(&h.app, "GET", &format!("/api/v1/projects/{id}"), None, None, false).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&h.app, "GET", &format!("/api/v1/projects/{id}"), Some(&b), None, false).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(call(&h.app, "GET", "/api/v1/projects", Some(&b), None, false).await.body, json!([]));
    let mut doc = created.body["document"].clone();
    doc["name"] = json!("Bob was here");
    assert_eq!(
        call(
            &h.app,
            "PUT",
            &format!("/api/v1/projects/{id}"),
            Some(&b),
            Some(json!({"baseRevision": 1, "document": doc})),
            true
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&h.app, "DELETE", &format!("/api/v1/projects/{id}"), Some(&b), None, true).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &h.app,
            "PUT",
            &format!("/api/v1/projects/{id}"),
            Some(&a),
            Some(json!({"baseRevision": 1, "document": doc})),
            false
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );

    // Owner saves; stale base revision is refused.
    doc["name"] = json!("Renamed by Alice");
    let s1 = call(
        &h.app,
        "PUT",
        &format!("/api/v1/projects/{id}"),
        Some(&a),
        Some(json!({"baseRevision": 1, "document": doc})),
        true,
    )
    .await;
    assert_eq!(s1.body["revision"], 2);
    let stale = call(
        &h.app,
        "PUT",
        &format!("/api/v1/projects/{id}"),
        Some(&a),
        Some(json!({"baseRevision": 1, "document": doc})),
        true,
    )
    .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    let back = call(&h.app, "GET", &format!("/api/v1/projects/{id}"), Some(&a), None, false).await;
    assert_eq!(back.body["document"]["name"], "Renamed by Alice");
    assert_eq!(back.body["revision"], 2);

    let bootstrap = format!("/api/v1/projects/{id}/bootstrap");
    let opened = call(&h.app, "GET", &bootstrap, Some(&a), None, false).await;
    assert_eq!(opened.status, StatusCode::OK);
    assert_eq!(opened.body["project"], back.body);
    assert_eq!(opened.body["account"]["email"], "alice@example.com");
    assert_eq!(opened.body["datasets"], json!([]));
    assert_eq!(opened.body["jobs"], json!([]));
    assert_eq!(opened.body["catalog"], call(&h.app, "GET", "/api/v1/catalog", None, None, false).await.body);
    assert_eq!(opened.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(call(&h.app, "GET", &bootstrap, Some(&b), None, false).await.status, StatusCode::NOT_FOUND);
    assert_eq!(call(&h.app, "GET", &bootstrap, None, None, false).await.status, StatusCode::UNAUTHORIZED);

    // Spatial metadata: the project extent is indexed in PostGIS.
    let near = call(&h.app, "GET", "/api/v1/projects?bbox=4.3,51.9,4.4,52.1", Some(&a), None, false).await;
    assert_eq!(near.body.as_array().unwrap().len(), 1);
    let far = call(&h.app, "GET", "/api/v1/projects?bbox=10,40,11,41", Some(&a), None, false).await;
    assert_eq!(far.body, json!([]));

    // Invalid document rejected by the shared schema.
    let mut invalid = doc.clone();
    invalid["basemap"] = json!("moon");
    assert_eq!(
        call(
            &h.app,
            "PUT",
            &format!("/api/v1/projects/{id}"),
            Some(&a),
            Some(json!({"baseRevision": 2, "document": invalid})),
            true
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );

    // Logout revokes the session.
    assert_eq!(
        call(&h.app, "POST", "/api/v1/auth/logout", Some(&a), None, true).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&h.app, "GET", "/api/v1/auth/me", Some(&a), None, false).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_project_saved_by_a_newer_app_is_read_only_here() {
    let Some(h) = harness().await else {
        eprintln!("no test database; skipping");
        return;
    };
    let a = register(&h.app, "carol@example.com").await;
    let created =
        call(&h.app, "POST", "/api/v1/projects", Some(&a), Some(json!({"document": example()})), true).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let id = created.body["id"].as_str().unwrap().to_string();
    // A newer app saved the project in a format this build does not know.
    let future = solvor_contracts::PROJECT_SCHEMA_VERSION + 1;
    let url = format!("{}/{}", h.admin_url.rsplit_once('/').unwrap().0, h.db_name);
    let mut c = PgConnection::connect(&url).await.unwrap();
    sqlx::query(
        "UPDATE projects SET document = jsonb_set(document, '{schemaVersion}', to_jsonb($2::int)) || '{\"futureField\": \"kept\"}'::jsonb WHERE id = $1",
    )
    .bind(&id)
    .bind(future as i32)
    .execute(&mut c)
    .await
    .unwrap();
    let got = call(&h.app, "GET", &format!("/api/v1/projects/{id}"), Some(&a), None, false).await;
    assert_eq!(got.status, StatusCode::OK, "{:?}", got.body);
    assert_eq!(got.body["newerSchema"], future);
    assert_eq!(got.body["document"]["futureField"], "kept");
    // Saving this build's document over it is refused with a reason and an action.
    let put = call(
        &h.app,
        "PUT",
        &format!("/api/v1/projects/{id}"),
        Some(&a),
        Some(json!({"baseRevision": 1, "document": created.body["document"]})),
        true,
    )
    .await;
    assert_eq!(put.status, StatusCode::CONFLICT, "{:?}", put.body);
    assert_eq!(put.body["code"], "newer_version");
    assert!(put.body["message"].as_str().unwrap().contains("newer version of Solvor GIS"), "{:?}", put.body);
    let again = call(&h.app, "GET", &format!("/api/v1/projects/{id}"), Some(&a), None, false).await;
    assert_eq!(again.body["document"]["futureField"], "kept");
}

#[tokio::test]
async fn per_user_quotas_refuse_with_a_reason_and_an_action() {
    let Some(h) = harness_with(
        "
[quotas]
active_jobs_per_user = 0
uploads_mb_per_user = 0
datasets_per_user = 0
",
    )
    .await
    else {
        eprintln!("no test database; skipping");
        return;
    };
    let a = register(&h.app, "dave@example.com").await;
    let created =
        call(&h.app, "POST", "/api/v1/projects", Some(&a), Some(json!({"document": example()})), true).await;
    let pid = created.body["id"].as_str().unwrap().to_string();
    // Datasets: at the limit, a working copy is refused with a reason and an action.
    let wc = call(
        &h.app,
        "POST",
        &format!("/api/v1/projects/{pid}/datasets/copy-public"),
        Some(&a),
        Some(json!({"logicalId": "osm.water"})),
        true,
    )
    .await;
    assert_eq!(wc.status, StatusCode::TOO_MANY_REQUESTS, "{:?}", wc.body);
    assert_eq!(wc.body["code"], "quota_exceeded");
    assert!(wc.body["action"].as_str().unwrap().contains("Remove layers"));
    // Jobs: at the limit, a submission is refused the same way.
    let job = call(&h.app, "POST", &format!("/api/v1/projects/{pid}/jobs"), Some(&a),
        Some(json!({"steps": [{"spec": {"tool": "buffer", "input": {"kind": "public", "logicalId": "osm.water"}, "distanceM": 10}}]})), true).await;
    assert_eq!(job.status, StatusCode::TOO_MANY_REQUESTS, "{:?}", job.body);
    assert_eq!(job.body["code"], "quota_exceeded");
    // Another account is not affected by this one's usage (quotas are per user).
    let b = register(&h.app, "erin@example.com").await;
    assert_eq!(call(&h.app, "GET", "/api/v1/projects", Some(&b), None, false).await.status, StatusCode::OK);
}

/// Value of an unlabelled (or exactly labelled) metric line in Prometheus text.
fn metric(text: &str, name: &str) -> Option<f64> {
    text.lines().find(|l| l.starts_with(&format!("{name} "))).and_then(|l| l.rsplit(' ').next()?.parse().ok())
}

#[tokio::test]
async fn metrics_need_the_monitoring_token_and_count_errors_and_queues() {
    let Some(h) = harness().await else {
        eprintln!("no test database; skipping");
        return;
    };
    // SAFETY: only this test reads or writes SOLVOR_METRICS_TOKEN.
    unsafe { std::env::remove_var("SOLVOR_METRICS_TOKEN") };
    assert_eq!(call(&h.app, "GET", "/api/v1/metrics", None, None, false).await.status, StatusCode::NOT_FOUND);
    unsafe { std::env::set_var("SOLVOR_METRICS_TOKEN", "monitor-only") };
    assert_eq!(
        call(&h.app, "GET", "/api/v1/metrics", None, None, false).await.status,
        StatusCode::UNAUTHORIZED
    );
    // Produce a typed error and a 4xx.
    assert_eq!(
        call(&h.app, "GET", "/api/v1/no-such-route", None, None, false).await.status,
        StatusCode::NOT_FOUND
    );
    let req = Request::builder()
        .method("GET")
        .uri("/api/v1/metrics")
        .header(header::AUTHORIZATION, "Bearer monitor-only")
        .body(Body::empty())
        .unwrap();
    let res = h.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let text = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(text.contains("# TYPE solvor_http_responses_total counter"), "{text}");
    assert!(
        text.lines()
            .any(|l| l.starts_with("solvor_http_responses_total{class=\"4xx\"} ") && !l.ends_with(" 0")),
        "{text}"
    );
    assert!(text.lines().any(|l| l.starts_with("solvor_api_errors_total{code=\"not_found\"} ")), "{text}");
    for name in [
        "solvor_jobs_queued",
        "solvor_jobs_oldest_queued_seconds",
        "solvor_jobs_stale_leases",
        "solvor_upstream_throttled_total",
        "solvor_download_errors_total",
    ] {
        assert!(metric(&text, name).is_some(), "{name} missing: {text}");
    }
    assert!(metric(&text, "solvor_database_bytes").unwrap() > 1_000_000.0);
    unsafe { std::env::remove_var("SOLVOR_METRICS_TOKEN") };
}

#[tokio::test]
async fn publish_revision_read_publicly_then_unpublish() {
    let Some(h) = harness().await else { return };
    let a = register(&h.app, "carol@example.com").await;
    let b = register(&h.app, "dave@example.com").await;
    let mut doc = example();
    // A private (non-catalog) layer must never reach the public map.
    doc["layerTree"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind": "layer", "id": "private", "name": "My private upload",
        "source": {"datasetLogicalId": "user.upload.123"}, "visible": true, "opacity": 1}));
    let created =
        call(&h.app, "POST", "/api/v1/projects", Some(&a), Some(json!({"document": doc})), true).await;
    let id = created.body["id"].as_str().unwrap().to_string();

    let no_consent = call(
        &h.app,
        "POST",
        &format!("/api/v1/projects/{id}/publications"),
        Some(&a),
        Some(json!({"revision": 1})),
        true,
    )
    .await;
    assert_eq!(no_consent.status, StatusCode::BAD_REQUEST);
    let draft = call(
        &h.app,
        "POST",
        &format!("/api/v1/projects/{id}/publications"),
        Some(&a),
        Some(json!({"revision": 7, "consent": true})),
        true,
    )
    .await;
    assert_eq!(draft.status, StatusCode::CONFLICT);
    let other = call(
        &h.app,
        "POST",
        &format!("/api/v1/projects/{id}/publications"),
        Some(&b),
        Some(json!({"revision": 1, "consent": true})),
        true,
    )
    .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);

    let p = call(
        &h.app,
        "POST",
        &format!("/api/v1/projects/{id}/publications"),
        Some(&a),
        Some(json!({"revision": 1, "consent": true, "title": "Delft walk"})),
        true,
    )
    .await;
    assert_eq!(p.status, StatusCode::CREATED, "{:?}", p.body);
    let token = p.body["token"].as_str().unwrap().to_string();
    // Only pinned public layers are published: the example's own data layer and live WMS layer are left out.
    assert_eq!(p.body["excludedLayers"], json!(["Survey points", "Relief (WMS)", "My private upload"]));

    let public = call(&h.app, "GET", &format!("/api/v1/public/{token}"), None, None, false).await;
    assert_eq!(public.status, StatusCode::OK);
    assert_eq!(public.headers.get(header::CACHE_CONTROL).unwrap(), "public, max-age=60");
    assert!(solvor_contracts::validate("publication.schema.json", &public.body).is_empty());
    let text = String::from_utf8(public.bytes.clone()).unwrap();
    assert!(!text.contains(&id), "public map leaks the project id");
    assert!(!text.contains("carol@example.com") && !text.contains("user.upload.123"));
    assert_eq!(public.body["title"], "Delft walk");

    // Later edits do not change the published revision.
    let mut d2 = created.body["document"].clone();
    d2["name"] = json!("Edited after publishing");
    call(
        &h.app,
        "PUT",
        &format!("/api/v1/projects/{id}"),
        Some(&a),
        Some(json!({"baseRevision": 1, "document": d2})),
        true,
    )
    .await;
    let again = call(&h.app, "GET", &format!("/api/v1/public/{token}"), None, None, false).await;
    assert_eq!(again.body["revision"], 1);

    assert_eq!(
        call(&h.app, "DELETE", &format!("/api/v1/publications/{token}"), Some(&b), None, true).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&h.app, "DELETE", &format!("/api/v1/publications/{token}"), Some(&a), None, true).await.status,
        StatusCode::NO_CONTENT
    );
    let gone = call(&h.app, "GET", &format!("/api/v1/public/{token}"), None, None, false).await;
    assert_eq!(gone.status, StatusCode::GONE);
    assert_eq!(gone.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    let listed =
        call(&h.app, "GET", &format!("/api/v1/projects/{id}/publications"), Some(&a), None, false).await;
    assert!(listed.body[0]["revokedAt"].is_string());
    assert_eq!(
        call(&h.app, "GET", "/api/v1/public/AAAAAAAAAAAAAAAAAAAAAA", None, None, false).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn engine_endpoints_match_the_engine_and_data_supports_ranges() {
    let Some(h) = harness().await else { return };
    let a = register(&h.app, "erin@example.com").await;
    let poly = json!({"type": "Polygon", "coordinates": [[[4.3585, 52.0110], [4.3605, 52.0110], [4.3605, 52.0125], [4.3585, 52.0125], [4.3585, 52.0110]]]});
    for predicate in ["intersects", "within"] {
        let body = json!({"datasetLogicalId": "osm.buildings", "geometry": poly, "predicate": predicate});
        let api = call(&h.app, "POST", "/api/v1/query", Some(&a), Some(body.clone()), true).await;
        assert_eq!(api.status, StatusCode::OK, "{:?}", api.body);
        let Resolved::Features { gpkg, layer } = h.dataset.resolve("osm.buildings").unwrap() else {
            panic!()
        };
        let q: FeatureQuery = serde_json::from_value(body).unwrap();
        let direct = query::query(&gpkg, &layer, &q).unwrap();
        assert_eq!(api.body["ids"], json!(direct.ids), "hosted and engine results differ for {predicate}");
        let _ = Predicate::Intersects;
    }
    let anon = call(
        &h.app,
        "POST",
        "/api/v1/query",
        None,
        Some(json!({"datasetLogicalId": "osm.buildings", "geometry": poly, "predicate": "within"})),
        true,
    )
    .await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED);
    let bad = call(
        &h.app,
        "POST",
        "/api/v1/query",
        Some(&a),
        Some(json!({"datasetLogicalId": "osm.buildings", "geometry": poly, "predicate": "near"})),
        true,
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);

    let elev = call(
        &h.app,
        "POST",
        "/api/v1/elevation",
        Some(&a),
        Some(json!({"points": [[4.3571, 52.0116]]})),
        true,
    )
    .await;
    assert!(elev.body["samples"][0]["elevationM"].is_number());

    let cat = call(&h.app, "GET", "/api/v1/catalog", None, None, false).await;
    let (id, ver) = (cat.body["id"].as_str().unwrap(), cat.body["version"].as_str().unwrap());
    let path = cat.body["sources"]["osm"]["path"].as_str().unwrap();
    let mut req = Request::builder()
        .uri(format!("/data/{id}/{ver}/{path}"))
        .header(header::RANGE, "bytes=0-126")
        .body(Body::empty())
        .unwrap();
    let res = h.app.clone().oneshot(std::mem::replace(&mut req, Request::new(Body::empty()))).await.unwrap();
    assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
    assert!(res.headers()[header::CONTENT_RANGE].to_str().unwrap().starts_with("bytes 0-126/"));
    assert_eq!(&res.into_body().collect().await.unwrap().to_bytes()[..7], b"PMTiles");
    let outside = call(&h.app, "GET", &format!("/data/{id}/{ver}/../catalog.json"), None, None, false).await;
    assert_ne!(outside.status, StatusCode::OK);
    let wrong_ver = call(&h.app, "GET", &format!("/data/{id}/0000/{path}"), None, None, false).await;
    assert_eq!(wrong_ver.status, StatusCode::NOT_FOUND);

    let sprite = cat.body["sprite"].as_str().unwrap();
    let sprite_json = format!("{sprite}.json");
    let files =
        ["glyphs/Noto%20Sans%20Regular/0-255.pbf", "glyphs/Noto%20Sans%20Medium/0-255.pbf", &sprite_json];
    let mut expected = Vec::new();
    for path in files {
        let file = call(&h.app, "GET", &format!("/data/{id}/{ver}/{path}"), None, None, false).await;
        assert_eq!(file.status, StatusCode::OK);
        expected.extend_from_slice(&(file.bytes.len() as u32).to_le_bytes());
        expected.extend_from_slice(&file.bytes);
    }
    let assets = format!("/data-assets/{id}/{ver}");
    let list = files.join("%0A");
    let batch = call(&h.app, "GET", &format!("{assets}?files={list}"), None, None, false).await;
    assert_eq!(batch.status, StatusCode::OK);
    assert_eq!(batch.bytes, expected);
    let unlisted_type = call(&h.app, "GET", &format!("{assets}?files={path}"), None, None, false).await;
    assert_eq!(unlisted_type.status, StatusCode::BAD_REQUEST);
}
