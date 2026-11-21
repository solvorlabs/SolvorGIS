//! Job backbone (ANALYSIS-05 and the Phase 3 runner): state machine, chains, recipes, isolated
//! workers, cancellation with a kill after the grace period, scratch budgets, interruption,
//! staging clean-up and reproducible re-runs.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use gdal::{
    DriverManager,
    spatial_ref::{AxisMappingStrategy, SpatialRef},
    vector::{Feature, Geometry, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
};
use serde_json::{Value, json};
use solvor_workspace_data::{
    analysis::{AnalysisSpec, JobError, Progress},
    blobs::Blobs,
    import::{ImportOptions, import},
    jobs::{
        JobClass, JobId, JobRecord, JobState, JobStore, NewJob, Outcome, PublicData, RecipeDefinition,
        local::LocalJobStore,
        prepare, resolve_recipe,
        runner::{JobHost, Runner, RunnerConfig, WorkerMode, gc_staging, job_dir},
    },
    store::{FeatureStore, gpkg::GpkgStore},
};

const OWNER: &str = "local";
const PROJECT: &str = "p1";

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solvor-jobs-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_layer(
    path: &Path,
    name: &str,
    epsg: u32,
    fields: &[(&str, OGRFieldType::Type)],
    rows: &[(String, Vec<Value>)],
) {
    let drv = DriverManager::get_driver_by_name("GPKG").unwrap();
    let mut ds = drv.create_vector_only(path).unwrap();
    let mut srs = SpatialRef::from_epsg(epsg).unwrap();
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let lyr = ds
        .create_layer(LayerOptions {
            name,
            srs: Some(&srs),
            ty: OGRwkbGeometryType::wkbUnknown,
            options: None,
        })
        .unwrap();
    lyr.create_defn_fields(fields).unwrap();
    for (wkt, vals) in rows {
        let mut f = Feature::new(lyr.defn()).unwrap();
        f.set_geometry(Geometry::from_wkt(wkt).unwrap()).unwrap();
        for (i, v) in vals.iter().enumerate() {
            match v {
                Value::String(s) => f.set_field_string(i, s).unwrap(),
                Value::Number(n) => f.set_field_integer64(i, n.as_i64().unwrap()).unwrap(),
                _ => {}
            }
        }
        f.create(&lyr).unwrap();
    }
}

struct Host {
    root: PathBuf,
    mode: WorkerMode,
}

struct Public(PathBuf);

impl PublicData for Public {
    fn layer(&self, logical_id: &str) -> anyhow::Result<solvor_workspace_data::jobs::PublicLayer> {
        match logical_id {
            "test.zones" => Ok((self.0.join("zones.gpkg"), "zones".into(), "v1".into(), 2, None)),
            other => anyhow::bail!("{other} is not in the installed data set"),
        }
    }
}

impl JobHost for Host {
    fn store(&self, _owner: &str, project: &str) -> anyhow::Result<Box<dyn FeatureStore>> {
        Ok(Box::new(GpkgStore::open(self.root.join("projects").join(project).join("data.gpkg"))?))
    }
    fn blobs(&self) -> Blobs {
        Blobs::new(self.root.join("blobs"))
    }
    fn public(&self, _owner: &str, _project: &str) -> anyhow::Result<Box<dyn PublicData>> {
        Ok(Box::new(Public(self.root.join("public"))))
    }
    fn staging(&self) -> PathBuf {
        self.root.join("staging")
    }
    fn worker(&self) -> WorkerMode {
        self.mode.clone()
    }
}

fn worker_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_solvor-analysis-worker"))
}

fn process(env: Vec<(String, String)>) -> WorkerMode {
    WorkerMode::Process { exe: worker_exe(), args: vec![], env }
}

/// A workspace with one user layer of points (RD New) and a public zones layer.
fn setup(tag: &str, mode: WorkerMode) -> (Arc<Host>, String) {
    let root = tmp(tag);
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::create_dir_all(root.join("projects").join(PROJECT)).unwrap();
    write_layer(
        &root.join("public").join("zones.gpkg"),
        "zones",
        28992,
        &[("zone", OGRFieldType::OFTString)],
        &[
            (
                "POLYGON((84000 446000,85000 446000,85000 447000,84000 447000,84000 446000))".into(),
                vec![json!("north")],
            ),
            (
                "POLYGON((84000 445000,85000 445000,85000 446000,84000 446000,84000 445000))".into(),
                vec![json!("south")],
            ),
        ],
    );
    let mut rows = Vec::new();
    for i in 0..40 {
        rows.push((format!("POINT({} {})", 84100 + (i % 8) * 100, 445100 + (i / 8) * 225), vec![json!(i)]));
    }
    let src = root.join("points.gpkg");
    write_layer(&src, "points", 28992, &[("n", OGRFieldType::OFTInteger64)], &rows);
    let host = Arc::new(Host { root: root.clone(), mode });
    let store = host.store(OWNER, PROJECT).unwrap();
    let rec = import(
        store.as_ref(),
        &host.blobs(),
        &ImportOptions { key: format!("{}|points", src.to_string_lossy()), ..Default::default() },
        true,
    )
    .unwrap();
    (host, rec.dataset.id)
}

fn spec(v: Value) -> AnalysisSpec {
    serde_json::from_value(v).unwrap()
}

fn submit(
    jobs: &dyn JobStore,
    host: &Host,
    specs: Vec<(Value, Vec<usize>)>,
    max_parallel: i64,
) -> Vec<JobRecord> {
    let store = host.store(OWNER, PROJECT).unwrap();
    let public = host.public(OWNER, PROJECT).unwrap();
    let mut new = Vec::new();
    for (i, (s, deps)) in specs.into_iter().enumerate() {
        let (spec, class) = prepare(store.as_ref(), public.as_ref(), spec(s), i).unwrap();
        new.push(NewJob { spec, class, depends_on: deps });
    }
    jobs.submit(OWNER, PROJECT, "test", max_parallel, new).unwrap().1
}

fn wait(jobs: &dyn JobStore, id: &JobId, pred: impl Fn(&JobRecord) -> bool, secs: u64) -> JobRecord {
    let t0 = Instant::now();
    loop {
        let j = jobs.get(OWNER, id).unwrap();
        if pred(&j) {
            return j;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(secs),
            "timed out waiting for {id}: {:?} {:?}",
            j.state,
            j.error
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn cfg() -> RunnerConfig {
    RunnerConfig {
        interactive_workers: 2,
        slow_workers: 1,
        cancel_grace: Duration::from_secs(1),
        heartbeat_secs: 1,
        lease_secs: 10,
        ..Default::default()
    }
}

fn ds(id: &str) -> Value {
    json!({"kind": "dataset", "id": id})
}

#[test]
fn state_machine_dependencies_fencing_retry_and_rehydrate() {
    let root = tmp("store");
    let jobs = LocalJobStore::open(&root.join("jobs.sqlite")).unwrap();
    let s = spec(json!({"tool": "centroid", "input": ds("x")}));
    let new = |deps: Vec<usize>| NewJob { spec: s.clone(), class: JobClass::Interactive, depends_on: deps };
    let (chain, recs) =
        jobs.submit(OWNER, PROJECT, "c", 1, vec![new(vec![]), new(vec![0]), new(vec![1])]).unwrap();
    assert_eq!(recs.iter().map(|r| r.state).collect::<Vec<_>>(), vec![JobState::Queued; 3]);
    // Only the first step is runnable; the chain runs one job at a time.
    let (j0, t0) = jobs.claim("w", JobClass::Interactive, 30).unwrap().unwrap();
    assert_eq!(j0.id, recs[0].id);
    assert!(jobs.claim("w", JobClass::Interactive, 30).unwrap().is_none(), "step 1 waits for step 0");
    assert!(jobs.claim("w", JobClass::Slow, 30).unwrap().is_none());
    // Fencing: a wrong token cannot commit, report progress or heartbeat.
    assert!(!jobs.finish(&j0.id, "stale", Outcome::Failed(JobError::new("internal", "x"))).unwrap());
    assert!(!jobs.heartbeat(&j0.id, "stale", 30).unwrap());
    assert!(jobs.progress(&j0.id, &t0, &Progress { done: 5, total: Some(10), stage: "x".into() }).unwrap());
    // Step 0 fails: its dependents are cancelled with dependency_failed.
    assert!(jobs.finish(&j0.id, &t0, Outcome::Failed(JobError::new("invalid_input", "boom"))).unwrap());
    let all = jobs.chain_jobs(OWNER, &chain.id).unwrap();
    assert_eq!(all[1].state, JobState::Cancelled);
    assert_eq!(all[2].error.as_ref().unwrap().code, "dependency_failed");
    // Retry re-queues the job and the dependents it cancelled, with the next generation.
    let r = jobs.retry(OWNER, &j0.id).unwrap();
    assert_eq!((r.state, r.generation), (JobState::Queued, 2));
    let all = jobs.chain_jobs(OWNER, &chain.id).unwrap();
    assert!(all.iter().all(|j| j.state == JobState::Queued));
    // Expired lease: the job returns to the queue.
    let (j, _) = jobs.claim("w", JobClass::Interactive, 0).unwrap().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(jobs.reap_expired(3).unwrap(), 1);
    assert_eq!(jobs.get(OWNER, &j.id).unwrap().state, JobState::Queued);
    // Restart while running: rehydrate marks it failed (interrupted, retryable).
    let (j, _) = jobs.claim("w", JobClass::Interactive, 30).unwrap().unwrap();
    assert_eq!(jobs.rehydrate().unwrap(), 1);
    let j = jobs.get(OWNER, &j.id).unwrap();
    assert_eq!(j.state, JobState::Failed);
    assert!(j.error.as_ref().is_some_and(|e| e.code == "interrupted" && e.retryable));
    // Owners are isolated.
    assert!(jobs.get("someone-else", &j.id).is_err());
    // Cancelling a queued job is immediate.
    let (_, more) = jobs.submit(OWNER, PROJECT, "c2", 1, vec![new(vec![])]).unwrap();
    assert_eq!(jobs.request_cancel(OWNER, &more[0].id).unwrap().state, JobState::Cancelled);
}

#[test]
fn chain_runs_in_isolated_workers_registers_outputs_and_reruns_identically() {
    let (host, pid) = setup("chain", process(vec![]));
    let jobs: Arc<dyn JobStore> = Arc::new(LocalJobStore::open(&host.root.join("jobs.sqlite")).unwrap());
    let runner = Runner::start(jobs.clone(), host.clone(), cfg());
    let recs = submit(
        jobs.as_ref(),
        &host,
        vec![
            (json!({"tool": "buffer", "input": ds(&pid), "distanceM": 30.0}), vec![]),
            (
                json!({"tool": "spatialJoin", "target": {"kind": "step", "step": 0}, "join": {"kind": "public", "logicalId": "test.zones"},
                       "predicate": "intersects", "cardinality": "oneToOne"}),
                vec![0],
            ),
        ],
        2,
    );
    runner.wake();
    let last = wait(jobs.as_ref(), &recs[1].id, |j| j.state.terminal(), 120);
    assert_eq!(last.state, JobState::Succeeded, "{:?}", last.error);
    let first = jobs.get(OWNER, &recs[0].id).unwrap();
    let r0 = first.result.clone().unwrap();
    let r1 = last.result.clone().unwrap();
    assert_eq!(r0.feature_count, 40);
    assert_eq!(r1.feature_count, 40);
    assert_eq!(r1.stats["matched"], json!(40));
    // Output registered with lineage: tool, pinned inputs, engine, digest.
    let store = host.store(OWNER, PROJECT).unwrap();
    let out = store.get(&r1.outputs[0]).unwrap();
    let step = &out.lineage[0];
    assert_eq!(step.op, "analysis");
    assert_eq!(step.detail["tool"], json!("spatialJoin"));
    assert_eq!(step.detail["digest"], json!(r1.digest));
    assert!(step.detail["engine"].as_str().unwrap().starts_with("solvor-analysis/"));
    assert_eq!(step.detail["inputs"][1]["version"], json!("v1"));
    assert!(out.fields.iter().any(|f| f.name == "j_zone"));
    // Staging of finished jobs is removed.
    assert!(!job_dir(&host.staging(), &first.id, 1).exists());
    // Re-run from a recipe: the pinned inputs resolve and the outputs are identical.
    let def = RecipeDefinition {
        steps: vec![
            NewJob { spec: first.spec.clone(), class: first.class, depends_on: vec![] },
            NewJob { spec: last.spec.clone(), class: last.class, depends_on: vec![0] },
        ],
        max_parallel: 1,
        engine: r1.engine.clone(),
        digests: vec![Some(r0.digest.clone()), Some(r1.digest.clone())],
    };
    let saved = jobs.save_recipe(OWNER, PROJECT, "buffer + zones", &def).unwrap();
    let back = jobs.recipe(OWNER, &saved.id).unwrap();
    let (steps, missing) = resolve_recipe(
        &back.definition,
        store.as_ref(),
        host.public(OWNER, PROJECT).unwrap().as_ref(),
        &BTreeMap::new(),
    );
    assert!(missing.is_empty(), "{missing:?}");
    let (_, again) = jobs.submit(OWNER, PROJECT, "replay", 1, steps).unwrap();
    runner.wake();
    let rerun = wait(jobs.as_ref(), &again[1].id, |j| j.state.terminal(), 120);
    assert_eq!(
        rerun.result.as_ref().unwrap().digest,
        r1.digest,
        "same pinned inputs and engine → same output"
    );
    // An edit makes the pinned revision stale: replay asks for a resolution first.
    let rec = store.get(&pid).unwrap();
    solvor_workspace_data::edit::apply_edit(
        store.as_ref(),
        &pid,
        &serde_json::from_value(json!({"baseRevision": rec.revision, "op": "delete", "fids": [1]})).unwrap(),
    )
    .unwrap();
    let (_, missing) = resolve_recipe(
        &back.definition,
        store.as_ref(),
        host.public(OWNER, PROJECT).unwrap().as_ref(),
        &BTreeMap::new(),
    );
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].key, "0.input");
    let res = BTreeMap::from([("0.input".to_string(), "current".to_string())]);
    let (steps, missing) =
        resolve_recipe(&back.definition, store.as_ref(), host.public(OWNER, PROJECT).unwrap().as_ref(), &res);
    assert!(missing.is_empty());
    assert!(
        matches!(steps[0].spec.tool.inputs()[0].1, solvor_workspace_data::analysis::InputRef::Dataset { revision: Some(r), .. } if *r == rec.revision + 1)
    );
    runner.stop();
}

#[test]
fn failed_step_cancels_dependents_and_keeps_completed_outputs() {
    let (host, pid) = setup("fail", process(vec![]));
    let jobs: Arc<dyn JobStore> = Arc::new(LocalJobStore::open(&host.root.join("jobs.sqlite")).unwrap());
    let runner = Runner::start(jobs.clone(), host.clone(), cfg());
    // Step 1 meets points on zone boundaries (y = 446000) without a boundary rule.
    let recs = submit(
        jobs.as_ref(),
        &host,
        vec![
            (json!({"tool": "centroid", "input": ds(&pid)}), vec![]),
            (
                json!({"tool": "pointInPolygon", "points": {"kind": "step", "step": 0}, "polygons": {"kind": "public", "logicalId": "test.zones"}}),
                vec![0],
            ),
            (json!({"tool": "centroid", "input": {"kind": "step", "step": 1}}), vec![1]),
        ],
        1,
    );
    runner.wake();
    let j2 = wait(jobs.as_ref(), &recs[2].id, |j| j.state.terminal(), 120);
    let j0 = jobs.get(OWNER, &recs[0].id).unwrap();
    let j1 = jobs.get(OWNER, &recs[1].id).unwrap();
    assert_eq!(j0.state, JobState::Succeeded);
    assert_eq!(j1.state, JobState::Failed);
    let e = j1.error.clone().unwrap();
    assert_eq!((e.code.as_str(), e.param.as_deref()), ("choice_required", Some("options.boundary")));
    assert_eq!(j2.state, JobState::Cancelled);
    assert_eq!(j2.error.unwrap().code, "dependency_failed");
    // Completed output stays usable.
    let store = host.store(OWNER, PROJECT).unwrap();
    assert!(store.get(&j0.result.unwrap().outputs[0]).is_ok());
    // Failed staging is kept for inspection, then collected.
    assert!(job_dir(&host.staging(), &j1.id, 1).exists());
    assert!(gc_staging(jobs.as_ref(), &host.staging(), Duration::ZERO).unwrap() >= 1);
    assert!(!job_dir(&host.staging(), &j1.id, 1).exists());
    runner.stop();
}

fn long_kde(pid: &str) -> Value {
    // A national-extent grid at 10 m cells: long enough to cancel mid-run.
    json!({"tool": "kde", "input": ds(pid), "bandwidthM": 2000.0, "cellM": 10.0, "extent": [3.3, 50.7, 7.3, 53.6]})
}

#[test]
fn cancel_mid_run_cleans_scratch_and_retries() {
    let (host, pid) = setup("cancel", process(vec![]));
    let jobs: Arc<dyn JobStore> = Arc::new(LocalJobStore::open(&host.root.join("jobs.sqlite")).unwrap());
    let runner = Runner::start(jobs.clone(), host.clone(), RunnerConfig { scratch_budget: 8 << 30, ..cfg() });
    let recs = submit(jobs.as_ref(), &host, vec![(long_kde(&pid), vec![])], 1);
    assert_eq!(recs[0].class, JobClass::Slow);
    runner.wake();
    let j = wait(
        jobs.as_ref(),
        &recs[0].id,
        |j| j.state == JobState::Running && j.progress.stage == "density" && j.progress.done > 0,
        120,
    );
    assert!(j.progress.total.is_some());
    let t0 = Instant::now();
    jobs.request_cancel(OWNER, &j.id).unwrap();
    let j = wait(jobs.as_ref(), &j.id, |j| j.state.terminal(), 30);
    assert_eq!(j.state, JobState::Cancelled);
    assert!(t0.elapsed() < Duration::from_secs(10), "cooperative cancel at the next band");
    assert!(!job_dir(&host.staging(), &j.id, 1).exists(), "scratch removed");
    // Retry runs a new generation in a fresh directory (cancel it again to keep the test short).
    let r = jobs.retry(OWNER, &j.id).unwrap();
    assert_eq!(r.generation, 2);
    runner.wake();
    let j = wait(jobs.as_ref(), &j.id, |j| j.state == JobState::Running && j.progress.done > 0, 120);
    assert!(job_dir(&host.staging(), &j.id, 2).exists());
    jobs.request_cancel(OWNER, &j.id).unwrap();
    assert_eq!(wait(jobs.as_ref(), &j.id, |j| j.state.terminal(), 30).state, JobState::Cancelled);
    runner.stop();
}

#[test]
fn stuck_worker_is_killed_after_the_grace_period() {
    let (host, pid) = setup("kill", process(vec![("SOLVOR_WORKER_TEST_HANG".into(), "1".into())]));
    let jobs: Arc<dyn JobStore> = Arc::new(LocalJobStore::open(&host.root.join("jobs.sqlite")).unwrap());
    let runner = Runner::start(jobs.clone(), host.clone(), cfg());
    let recs =
        submit(jobs.as_ref(), &host, vec![(json!({"tool": "centroid", "input": ds(&pid)}), vec![])], 1);
    runner.wake();
    let j = wait(jobs.as_ref(), &recs[0].id, |j| j.state == JobState::Running, 60);
    std::thread::sleep(Duration::from_millis(500));
    let t0 = Instant::now();
    jobs.request_cancel(OWNER, &j.id).unwrap();
    let j = wait(jobs.as_ref(), &j.id, |j| j.state.terminal(), 30);
    assert_eq!(j.state, JobState::Cancelled);
    assert!(j.error.unwrap().message.contains("did not stop"));
    let waited = t0.elapsed();
    assert!(waited >= Duration::from_secs(1) && waited < Duration::from_secs(8), "{waited:?}");
    runner.stop();
}

#[test]
fn scratch_budget_and_typed_input_errors() {
    let (host, pid) = setup("budget", process(vec![]));
    let jobs: Arc<dyn JobStore> = Arc::new(LocalJobStore::open(&host.root.join("jobs.sqlite")).unwrap());
    let runner = Runner::start(jobs.clone(), host.clone(), RunnerConfig { scratch_budget: 1 << 20, ..cfg() });
    let recs = submit(jobs.as_ref(), &host, vec![(long_kde(&pid), vec![])], 1);
    runner.wake();
    let j = wait(jobs.as_ref(), &recs[0].id, |j| j.state.terminal(), 120);
    assert_eq!(j.state, JobState::Failed);
    let e = j.error.unwrap();
    assert_eq!(e.code, "disk_space");
    assert!(e.action.is_some());
    runner.stop();
    // Submission-time errors are typed: a public layer the data set does not have.
    let store = host.store(OWNER, PROJECT).unwrap();
    let e = prepare(
        store.as_ref(),
        host.public(OWNER, PROJECT).unwrap().as_ref(),
        spec(json!({"tool": "centroid", "input": {"kind": "public", "logicalId": "osm.nowhere"}})),
        0,
    )
    .unwrap_err();
    assert_eq!(e.code, "offline_coverage");
    let e = prepare(
        store.as_ref(),
        host.public(OWNER, PROJECT).unwrap().as_ref(),
        spec(json!({"tool": "centroid", "input": ds("missing")})),
        0,
    )
    .unwrap_err();
    assert_eq!(e.code, "missing_resource");
}

/// Phase 4: rasters as inputs (read in place from the blob store), a chain of NDVI on two dates
/// and the change between them, a time series with dates filled from the datasets, and the
/// validity time carried onto the results. A vector where a raster is expected is refused.
#[test]
fn raster_chain_with_dates_and_result_times() {
    let (host, points) = setup("raster", process(vec![]));
    let store = host.store(OWNER, PROJECT).unwrap();
    let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/small/raster");
    let scene = |name: &str| {
        import(
            store.as_ref(),
            &host.blobs(),
            &ImportOptions {
                key: format!("{}|raster", fx.join(name).to_string_lossy()),
                ..Default::default()
            },
            true,
        )
        .unwrap()
        .dataset
    };
    let june = scene("s2_firenze_2025-06-13.tif");
    let aug = scene("s2_firenze_2025-08-22.tif");
    assert_eq!(
        june.time.as_ref().unwrap().start.as_deref(),
        Some("2025-06-13T00:00:00Z"),
        "date from the file name"
    );
    // Kinds are checked at submission.
    let public = host.public(OWNER, PROJECT).unwrap();
    let e = prepare(
        store.as_ref(),
        public.as_ref(),
        spec(json!({"tool": "index", "input": ds(&points), "index": "ndvi"})),
        0,
    )
    .unwrap_err();
    assert!(e.message.contains("takes a raster"), "{}", e.message);
    let e = prepare(
        store.as_ref(),
        public.as_ref(),
        spec(json!({"tool": "buffer", "input": ds(&june.id), "distanceM": 5})),
        0,
    )
    .unwrap_err();
    assert!(e.message.contains("takes a vector"), "{}", e.message);

    let jobs: Arc<dyn JobStore> = Arc::new(LocalJobStore::open(&host.root.join("jobs.sqlite")).unwrap());
    let runner = Runner::start(jobs.clone(), host.clone(), cfg());
    let recs = submit(
        jobs.as_ref(),
        &host,
        vec![
            (json!({"tool": "index", "input": ds(&june.id), "index": "ndvi"}), vec![]),
            (json!({"tool": "index", "input": ds(&aug.id), "index": "ndvi"}), vec![]),
            (
                json!({"tool": "change", "before": {"kind": "step", "step": 0}, "after": {"kind": "step", "step": 1}, "method": "difference"}),
                vec![0, 1],
            ),
            (
                json!({"tool": "timeSeries", "inputs": [ds(&june.id), ds(&aug.id)], "at": [11.25, 43.77], "index": "ndvi"}),
                vec![],
            ),
        ],
        2,
    );
    // Dates were pinned from the datasets at submission.
    match &recs[3].spec.tool {
        solvor_workspace_data::analysis::ToolSpec::TimeSeries { dates, .. } => {
            assert_eq!(
                dates,
                &vec![Some("2025-06-13T00:00:00Z".to_string()), Some("2025-08-22T00:00:00Z".to_string())]
            )
        }
        other => panic!("{other:?}"),
    }
    let done: Vec<JobRecord> =
        recs.iter().map(|r| wait(jobs.as_ref(), &r.id, |j| j.state == JobState::Succeeded, 120)).collect();
    let out = |j: &JobRecord| store.get(&j.result.as_ref().unwrap().outputs[0]).unwrap();
    let ndvi = out(&done[0]);
    assert_eq!(ndvi.kind, solvor_workspace_data::model::DatasetKind::Raster);
    let t = ndvi.time.unwrap();
    assert_eq!((t.start.as_deref(), t.product.as_str()), (Some("2025-06-13T00:00:00Z"), "derived"));
    let change = out(&done[2]).time.unwrap();
    assert_eq!(
        (change.start.as_deref(), change.end.as_deref()),
        (Some("2025-06-13T00:00:00Z"), Some("2025-08-23T00:00:00Z"))
    );
    let series = out(&done[3]);
    assert_eq!(series.time.as_ref().unwrap().field.as_deref(), Some("date"));
    assert_eq!(series.feature_count, 2);
    assert_eq!(done[3].result.as_ref().unwrap().stats["series"].as_array().unwrap().len(), 2);
    // The raster result is a COG in the blob store with the band and unit recorded.
    let ri = ndvi.raster.unwrap();
    assert_eq!(ri.band_names, vec!["NDVI"]);
    assert_eq!(ri.unit.as_deref(), Some("NDVI"));
    runner.stop();
}
