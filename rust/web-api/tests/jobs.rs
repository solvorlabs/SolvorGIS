//! Phase 3 hosted jobs: PostgreSQL claims with SKIP LOCKED and fenced leases, a chain over public
//! layers through the HTTP API (buffer → clip to a municipality → spatial join with boundaries),
//! history, cancel and retry, recipes and reproducible replay, owner isolation.
//!
//!   SOLVOR_TEST_DATABASE_URL=postgres://solvor:solvor-dev@127.0.0.1:54329/solvor cargo test -p solvor-web-api --test jobs

use std::{path::PathBuf, sync::Arc, time::Duration};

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
    analysis::{JobError, Progress},
    jobs::{JobClass, JobState, JobStore, NewJob, Outcome, pg::PgJobStore},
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

async fn harness(jobs_enabled: bool) -> Option<H> {
    let admin_url = std::env::var("SOLVOR_TEST_DATABASE_URL").ok()?;
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = dev_dataset_root(&repo, "solvor-delft")?;
    // SAFETY: set once before any worker starts; every test in this binary uses the same value.
    unsafe { std::env::set_var("SOLVOR_WORKER_EXE", env!("CARGO_BIN_EXE_solvor-web-api")) };
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let db_name = format!("solvor_jobs_{}_{}_{n}", std::process::id(), chrono::Utc::now().timestamp_millis());
    let mut admin = PgConnection::connect(&admin_url).await.unwrap();
    admin.execute(format!("CREATE DATABASE {db_name}").as_str()).await.unwrap();
    let url = format!("{}/{db_name}", admin_url.rsplit_once('/').unwrap().0);
    let db = PgPoolOptions::new().max_connections(16).connect(&url).await.unwrap();
    MIGRATOR.run(&db).await.unwrap();
    let files = std::env::temp_dir().join(format!("solvor-files-{db_name}"));
    let config: Config = toml::from_str(&format!(
        "environment = \"development\"\n[api]\nbind = \"127.0.0.1:0\"\npublic_base_url = \"http://test.local\"\n[storage]\nobject_store = \"file://{}\"\ndatabase_url_env = \"UNUSED\"\n[jobs]\nenabled = {jobs_enabled}\ncancel_grace_secs = 2\n",
        files.to_string_lossy().replace('\\', "/")
    ))
    .unwrap();
    // A leftover from an earlier run: start-up must not touch the store on the async thread, and
    // the runner removes the directory of an unknown job.
    std::fs::create_dir_all(files.join("staging").join(STALE).join("1")).unwrap();
    std::fs::write(files.join("staging").join(STALE).join("1").join("stale.txt"), b"x").unwrap();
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
    body: Value,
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
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    R { status, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null) }
}

async fn register(app: &Router, email: &str) -> String {
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/register")
        .header("x-solvor-request", "1")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"email": email, "password": "correct horse battery"}).to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    res.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap().split(';').next().unwrap().to_string()
}

fn example() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/contracts/examples/project.example.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

async fn project(app: &Router, cookie: &str) -> String {
    let p = call(app, "POST", "/api/v1/projects", cookie, Some(json!({"document": example()}))).await;
    assert_eq!(p.status, StatusCode::CREATED, "{:?}", p.body);
    p.body["id"].as_str().unwrap().to_string()
}

async fn wait_job(app: &Router, cookie: &str, id: &str, pred: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..1200 {
        let j = call(app, "GET", &format!("/api/v1/jobs/{id}"), cookie, None).await;
        if pred(&j.body) {
            return j.body;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("job {id} did not reach the expected state");
}

fn terminal(j: &Value) -> bool {
    matches!(j["state"].as_str(), Some("succeeded" | "failed" | "cancelled"))
}

const AOI: [f64; 4] = [4.345, 52.0, 4.375, 52.02];
const STALE: &str = "job_00000000000000000000000000";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pg_claims_skip_locked_rows_and_fence_leases() {
    let Some(h) = harness(false).await else {
        eprintln!("SOLVOR_TEST_DATABASE_URL not set or data set missing; skipping");
        return;
    };
    let cookie = register(&h.app, "lease@solvor.test").await;
    let pid = project(&h.app, &cookie).await;
    let owner: String = sqlx::query_scalar("SELECT owner_id FROM projects WHERE id = $1")
        .bind(&pid)
        .fetch_one(&h.db)
        .await
        .unwrap();
    let store = Arc::new(PgJobStore::new(h.db.clone(), tokio::runtime::Handle::current()));
    let spec: solvor_workspace_data::analysis::AnalysisSpec = serde_json::from_value(
        json!({"tool": "centroid", "input": {"kind": "public", "logicalId": "osm.pois"}}),
    )
    .unwrap();
    let new =
        move |deps: Vec<usize>| NewJob { spec: spec.clone(), class: JobClass::Interactive, depends_on: deps };
    let (s, o, p) = (store.clone(), owner.clone(), pid.clone());
    let (_, recs) = tokio::task::spawn_blocking(move || {
        s.submit(&o, &p, "parallel", 4, vec![new(vec![]), new(vec![]), new(vec![0])]).unwrap()
    })
    .await
    .unwrap();
    // Two workers claiming at the same time get different jobs; the dependent job is not offered.
    let (a, b) = (store.clone(), store.clone());
    let ta = tokio::task::spawn_blocking(move || a.claim("w1", JobClass::Interactive, 30).unwrap());
    let tb = tokio::task::spawn_blocking(move || b.claim("w2", JobClass::Interactive, 30).unwrap());
    let (ca, cb) = (ta.await.unwrap().unwrap(), tb.await.unwrap().unwrap());
    assert_ne!(ca.0.id, cb.0.id);
    assert_ne!(ca.1, cb.1, "each claim has its own lease token");
    let s = store.clone();
    let third =
        tokio::task::spawn_blocking(move || s.claim("w3", JobClass::Interactive, 30).unwrap()).await.unwrap();
    assert!(third.is_none(), "step 2 waits for step 0");
    // Fencing: stale tokens cannot heartbeat, report or commit.
    let s = store.clone();
    let (id_a, tok_a) = (ca.0.id.clone(), ca.1.clone());
    let ok = tokio::task::spawn_blocking(move || {
        assert!(!s.heartbeat(&id_a, "stale", 30).unwrap());
        assert!(!s.progress(&id_a, "stale", &Progress::default()).unwrap());
        assert!(!s.finish(&id_a, "stale", Outcome::Failed(JobError::new("internal", "x"))).unwrap());
        assert!(s.heartbeat(&id_a, &tok_a, 30).unwrap());
        s.finish(&id_a, &tok_a, Outcome::Failed(JobError::new("invalid_input", "boom"))).unwrap()
    })
    .await
    .unwrap();
    assert!(ok);
    // The failure cascades to the dependent only when it was the dependency.
    let s = store.clone();
    let (o, dep) = (owner.clone(), recs[2].id.clone());
    let dependent = tokio::task::spawn_blocking(move || s.get(&o, &dep).unwrap()).await.unwrap();
    if ca.0.id == recs[0].id {
        assert_eq!(dependent.state, JobState::Cancelled);
        assert_eq!(dependent.error.unwrap().code, "dependency_failed");
    }
    // An expired lease returns the job to the queue; the old token is then useless.
    sqlx::query("UPDATE jobs SET lease_expires = now() - interval '1 second' WHERE id = $1")
        .bind(&cb.0.id.0)
        .execute(&h.db)
        .await
        .unwrap();
    let s = store.clone();
    let (id_b, tok_b) = (cb.0.id.clone(), cb.1.clone());
    let (reaped, late) = tokio::task::spawn_blocking(move || {
        (s.reap_expired(3).unwrap(), s.finish(&id_b, &tok_b, Outcome::Cancelled(None)).unwrap())
    })
    .await
    .unwrap();
    assert_eq!(reaped, 1);
    assert!(!late, "a worker whose lease expired cannot commit");
    let state: String = sqlx::query_scalar("SELECT state FROM jobs WHERE id = $1")
        .bind(&cb.0.id.0)
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(state, "queued");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chain_over_public_layers_history_cancel_retry_and_replay() {
    let Some(h) = harness(true).await else {
        eprintln!("SOLVOR_TEST_DATABASE_URL not set or data set missing; skipping");
        return;
    };
    let app = &h.app;
    let a = register(app, "chain@solvor.test").await;
    let b = register(app, "other@solvor.test").await;
    let pid = project(app, &a).await;
    // The runner's first maintenance pass removed the stale staging directory.
    for _ in 0..100 {
        if !h.files.join("staging").join(STALE).exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!h.files.join("staging").join(STALE).exists(), "stale staging is collected");
    let tools = call(app, "GET", "/api/v1/tools", &a, None).await;
    assert!(tools.body["tools"].as_array().unwrap().len() >= 14);
    // Clipped road buffer, then a join with the municipal boundaries.
    let chain = json!({"name": "road buffer", "steps": [
        {"spec": {"tool": "buffer", "input": {"kind": "public", "logicalId": "osm.roads"}, "distanceM": 25.0,
                  "options": {"filter": "\"class\" IN ('primary', 'secondary')", "aoi": AOI}}},
        {"spec": {"tool": "clip", "input": {"kind": "step", "step": 0}, "clip": {"kind": "public", "logicalId": "osm.boundaries"},
                  "options": {"filters": {"clip": "\"name\" = 'Delft' AND \"admin_level\" = 8"}, "collapse": "drop"}}, "dependsOn": [0]},
        {"spec": {"tool": "spatialJoin", "target": {"kind": "step", "step": 1}, "join": {"kind": "public", "logicalId": "osm.boundaries"},
                  "predicate": "intersects", "cardinality": "oneToOne", "options": {"filters": {"join": "\"admin_level\" = 8"}}}, "dependsOn": [1]}
    ]});
    let s = call(app, "POST", &format!("/api/v1/projects/{pid}/jobs"), &a, Some(chain.clone())).await;
    assert_eq!(s.status, StatusCode::CREATED, "{:?}", s.body);
    let ids: Vec<String> =
        s.body["jobs"].as_array().unwrap().iter().map(|j| j["id"].as_str().unwrap().to_string()).collect();
    // Pinned on submission: the data-set version is recorded.
    assert!(s.body["jobs"][0]["spec"]["input"]["version"].is_string());
    let last = wait_job(app, &a, &ids[2], terminal).await;
    assert_eq!(last["state"], json!("succeeded"), "{last}");
    let clip = call(app, "GET", &format!("/api/v1/jobs/{}", ids[1]), &a, None).await.body;
    let n = clip["result"]["featureCount"].as_u64().unwrap();
    assert!(n > 0);
    assert_eq!(last["result"]["featureCount"].as_u64().unwrap(), n);
    assert_eq!(last["result"]["stats"]["matched"].as_u64().unwrap(), n, "every clipped buffer lies in Delft");
    // The output is a normal user dataset with analysis lineage.
    let out = last["result"]["outputs"][0].as_str().unwrap();
    let ds = call(app, "GET", &format!("/api/v1/projects/{pid}/datasets/{out}"), &a, None).await;
    assert_eq!(ds.body["lineage"][0]["op"], json!("analysis"));
    assert!(ds.body["fields"].as_array().unwrap().iter().any(|f| f["name"] == json!("j_name")));
    // History lists the chain; another account cannot see it.
    let hist = call(app, "GET", &format!("/api/v1/projects/{pid}/jobs"), &a, None).await;
    assert!(hist.body["jobs"].as_array().unwrap().len() >= 3);
    assert_eq!(
        call(app, "GET", &format!("/api/v1/jobs/{}", ids[0]), &b, None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(app, "GET", &format!("/api/v1/projects/{pid}/jobs"), &b, None).await.status,
        StatusCode::NOT_FOUND
    );
    // Save the chain as a recipe and replay it: identical outputs.
    let chain_id = s.body["chain"]["id"].as_str().unwrap();
    let r = call(
        app,
        "POST",
        &format!("/api/v1/projects/{pid}/recipes"),
        &a,
        Some(json!({"name": "Delft roads", "chainId": chain_id})),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let rid = r.body["id"].as_str().unwrap();
    let rp = call(app, "POST", &format!("/api/v1/recipes/{rid}/replay"), &a, Some(json!({}))).await;
    assert_eq!(rp.status, StatusCode::CREATED, "{:?}", rp.body);
    assert_eq!(rp.body["sameEngine"], json!(true));
    let again = rp.body["jobs"][2]["id"].as_str().unwrap();
    let rerun = wait_job(app, &a, again, terminal).await;
    assert_eq!(rerun["result"]["digest"], last["result"]["digest"]);
    // Cancel a slow job mid-run and retry it.
    let big = json!({"steps": [{"spec": {"tool": "kde", "input": {"kind": "public", "logicalId": "osm.pois"},
        "bandwidthM": 2000.0, "cellM": 10.0, "extent": [3.3, 50.7, 7.3, 53.6]}}]});
    let s = call(app, "POST", &format!("/api/v1/projects/{pid}/jobs"), &a, Some(big)).await;
    let kid = s.body["jobs"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(s.body["jobs"][0]["class"], json!("slow"));
    wait_job(app, &a, &kid, |j| j["state"] == json!("running") && j["progress"]["stage"] == json!("density"))
        .await;
    let t0 = std::time::Instant::now();
    // The API answers while the worker runs.
    let cat = call(app, "GET", "/api/v1/catalog", &a, None).await;
    assert_eq!(cat.status, StatusCode::OK);
    assert!(t0.elapsed() < Duration::from_secs(2));
    assert_eq!(
        call(app, "POST", &format!("/api/v1/jobs/{kid}/cancel"), &a, None).await.status,
        StatusCode::OK
    );
    let c = wait_job(app, &a, &kid, terminal).await;
    assert_eq!(c["state"], json!("cancelled"));
    let r = call(app, "POST", &format!("/api/v1/jobs/{kid}/retry"), &a, None).await;
    assert_eq!(r.body["generation"], json!(2));
    wait_job(app, &a, &kid, |j| j["state"] == json!("running")).await;
    call(app, "POST", &format!("/api/v1/jobs/{kid}/cancel"), &a, None).await;
    assert_eq!(wait_job(app, &a, &kid, terminal).await["state"], json!("cancelled"));
    // Typed submission errors.
    let bad = call(
        app,
        "POST",
        &format!("/api/v1/projects/{pid}/jobs"),
        &a,
        Some(json!({"steps": [{"spec": {"tool": "centroid", "input": {"kind": "dataset", "id": "nope"}}}]})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::CONFLICT);
    assert_eq!(bad.body["code"], json!("missing_resource"));
}
