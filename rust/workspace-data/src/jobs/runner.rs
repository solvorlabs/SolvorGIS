//! Job runner: claims jobs, stages pinned inputs, supervises the worker, validates and registers
//! the output, and commits the outcome under the lease.
//!
//! Supervision of a running worker, at most 250 ms between checks:
//! * progress is stored (throttled to 1 s); a refused update means the lease was lost;
//! * a heartbeat extends the lease every `heartbeat_secs`, outside any claim transaction;
//! * when the job is `cancel_requested`, the `cancel` marker is written; a worker that has not
//!   stopped after `cancel_grace` is killed;
//! * the staging directory is measured against the scratch budget.
//!
//! Output is registered only after it validates (feature count and geometry validity). The job
//! is then finished under the lease token. If the lease was lost meanwhile, the registered
//! dataset is dropped again, so a stale worker never leaves a result behind.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use gdal::{Dataset, vector::LayerAccess};
use serde_json::{Value, json};

use super::{
    JobClass, JobId, JobRecord, JobResult, JobState, JobStore, Outcome, PublicData,
    worker::{self, CANCEL_FILE, JOB_FILE, STATUS_FILE, Status, WORKER_FLAG},
};
use crate::{
    analysis::{self, InputRef, JobError, LayerFile, Progress, RunOutput, WorkerJob, dir_size},
    blobs::Blobs,
    crs,
    export::{self, Format},
    import::{self, ImportOptions, iso_wkb, new_record},
    model::{DatasetKind, FieldDef, LineageStep, NewFeature, TimeInfo},
    probe::{feature_field, feature_geometry},
    store::FeatureStore,
};

/// How workers run.
#[derive(Debug, Clone)]
pub enum WorkerMode {
    /// In a thread of this process (tests; cannot be killed, only cancelled cooperatively).
    InProcess,
    /// `exe <args…> --analysis-worker <dir>` as a child process, with extra environment.
    Process { exe: PathBuf, args: Vec<String>, env: Vec<(String, String)> },
}

/// What a host provides to the runner.
pub trait JobHost: Send + Sync + 'static {
    fn store(&self, owner: &str, project: &str) -> Result<Box<dyn FeatureStore>>;
    fn blobs(&self) -> Blobs;
    fn public(&self, owner: &str, project: &str) -> Result<Box<dyn PublicData>>;
    fn staging(&self) -> PathBuf;
    fn worker(&self) -> WorkerMode;
    /// Called after a job changed state (desktop: emit an event).
    fn changed(&self, _job: &JobRecord) {}
}

#[derive(Debug, Clone)]
pub struct RunnerConfig {
    pub interactive_workers: usize,
    pub slow_workers: usize,
    pub lease_secs: u64,
    pub heartbeat_secs: u64,
    pub cancel_grace: Duration,
    pub scratch_budget: u64,
    pub max_attempts: i64,
    /// Failed jobs keep their staging directory this long for inspection.
    pub keep_failed: Duration,
    pub worker_name: String,
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            interactive_workers: 2,
            slow_workers: 1,
            lease_secs: 30,
            heartbeat_secs: 5,
            cancel_grace: Duration::from_secs(5),
            scratch_budget: 4 << 30,
            max_attempts: 3,
            keep_failed: Duration::from_secs(24 * 3600),
            worker_name: format!("worker-{}", std::process::id()),
        }
    }
}

pub struct Runner {
    stop: Arc<AtomicBool>,
    wake: Arc<(Mutex<u64>, Condvar)>,
    threads: Vec<JoinHandle<()>>,
}

impl Runner {
    pub fn start(jobs: Arc<dyn JobStore>, host: Arc<dyn JobHost>, cfg: RunnerConfig) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(0u64), Condvar::new()));
        // Staging clean-up runs on the slow worker's first loop, never on the caller's thread:
        // a hosted caller is inside the async runtime, where the store may not block.
        let mut threads = Vec::new();
        let pools = [(JobClass::Interactive, cfg.interactive_workers), (JobClass::Slow, cfg.slow_workers)];
        for (class, n) in pools {
            for i in 0..n {
                let (jobs, host, cfg, stop, wake) =
                    (jobs.clone(), host.clone(), cfg.clone(), stop.clone(), wake.clone());
                let name = format!("{}-{}-{i}", cfg.worker_name, class.as_str());
                threads.push(
                    std::thread::Builder::new()
                        .name(name.clone())
                        .spawn(move || worker_loop(jobs, host, cfg, class, name, stop, wake))
                        .expect("spawn job worker"),
                );
            }
        }
        Self { stop, wake, threads }
    }

    /// Nudge idle workers (after a submission, cancel or retry).
    pub fn wake(&self) {
        let (m, c) = &*self.wake;
        *m.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        c.notify_all();
    }

    pub fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wake();
        for t in self.threads {
            let _ = t.join();
        }
    }
}

fn worker_loop(
    jobs: Arc<dyn JobStore>,
    host: Arc<dyn JobHost>,
    cfg: RunnerConfig,
    class: JobClass,
    name: String,
    stop: Arc<AtomicBool>,
    wake: Arc<(Mutex<u64>, Condvar)>,
) {
    let mut last_maint = Instant::now() - Duration::from_secs(3600);
    while !stop.load(Ordering::SeqCst) {
        if last_maint.elapsed() > Duration::from_secs(10) {
            last_maint = Instant::now();
            let _ = jobs.reap_expired(cfg.max_attempts);
            if class == JobClass::Slow {
                let _ = gc_staging(jobs.as_ref(), &host.staging(), cfg.keep_failed);
            }
        }
        let (generation, changed) = &*wake;
        let before_claim = *generation.lock().unwrap_or_else(|e| e.into_inner());
        match jobs.claim(&name, class, cfg.lease_secs) {
            Ok(Some((job, token))) => {
                host.changed(&job);
                execute(jobs.as_ref(), host.as_ref(), &cfg, job, &token);
                // Dependent jobs may now be runnable by any pool.
                *generation.lock().unwrap_or_else(|e| e.into_inner()) += 1;
                changed.notify_all();
            }
            Ok(None) | Err(_) => {
                let current = generation.lock().unwrap_or_else(|e| e.into_inner());
                // A job submitted during the claim may already have signalled us.
                let _ = changed.wait_timeout_while(current, Duration::from_secs(1), |n| {
                    *n == before_claim && !stop.load(Ordering::SeqCst)
                });
            }
        }
    }
}

/// Staging directory of a job generation.
pub fn job_dir(staging: &Path, id: &JobId, generation: i64) -> PathBuf {
    staging.join(id.as_str()).join(generation.to_string())
}

fn execute(jobs: &dyn JobStore, host: &dyn JobHost, cfg: &RunnerConfig, job: JobRecord, token: &str) {
    let dir = job_dir(&host.staging(), &job.id, job.generation);
    let started = Instant::now();
    let outcome = match run_job(jobs, host, cfg, &job, token, &dir, started) {
        Ok(Some(o)) => o,
        Ok(None) => return, // lease lost: another worker owns the job now
        Err(e) => Outcome::Failed(JobError::from_anyhow(&e)),
    };
    let (succeeded, failed) =
        (matches!(outcome, Outcome::Succeeded(_)), matches!(outcome, Outcome::Failed(_)));
    let outputs = match &outcome {
        Outcome::Succeeded(r) => r.outputs.clone(),
        _ => vec![],
    };
    // Scratch goes before the terminal state is written, so anyone who sees a finished job also
    // sees its staging gone (failed staging is kept for inspection and collected later).
    if !failed {
        remove_staging(&dir);
    }
    let committed = jobs.finish(&job.id, token, outcome).unwrap_or(false);
    if !committed && succeeded {
        // Fenced out: undo the registration so no orphan result remains.
        if let Ok(store) = host.store(&job.owner, &job.project) {
            for id in outputs {
                let _ = store.drop_dataset(&id);
            }
        }
    }
    if let Ok(Some(j)) = jobs.get_any(&job.id) {
        host.changed(&j);
    }
}

/// Remove a generation's staging directory, and the job's directory when no other generation
/// remains. Windows can refuse a delete briefly while a closing handle or a scanner still holds a
/// file, so it retries for a short while.
fn remove_staging(dir: &Path) {
    for attempt in 0..20 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) if attempt < 19 => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => {}
        }
    }
    if let Some(parent) = dir.parent() {
        let _ = std::fs::remove_dir(parent); // only when no other generation remains
    }
}

/// Routing graph and population product for tools that need them.
fn resolve_resources(host: &dyn JobHost, job: &JobRecord) -> Result<crate::location::Resources, JobError> {
    let mut res = crate::location::Resources::default();
    let tool = &job.spec.tool;
    if !tool.needs_routing() && !tool.needs_population() {
        return Ok(res);
    }
    let public = host.public(&job.owner, &job.project).map_err(|e| JobError::from_anyhow(&e))?;
    if tool.needs_routing() {
        res.routing = Some(public.routing().ok_or_else(|| {
            JobError::new("offline_coverage", "the routing graph is not installed on this device")
                .action("Download a package or data set that includes the routing graph.")
        })?);
    }
    if tool.needs_population() {
        res.population = Some(public.population().ok_or_else(|| {
            JobError::new("offline_coverage", "the population product is not installed on this device")
                .action("Download a package or data set that includes WorldPop population.")
        })?);
    }
    Ok(res)
}

/// Resolve inputs to files: snapshots of user datasets (at the pinned revision), public layers
/// in place, chain steps through the dependency's output.
fn stage_inputs(
    jobs: &dyn JobStore,
    host: &dyn JobHost,
    job: &JobRecord,
    dir: &Path,
) -> Result<BTreeMap<String, LayerFile>, JobError> {
    let store = host.store(&job.owner, &job.project).map_err(|e| JobError::from_anyhow(&e))?;
    let public = host.public(&job.owner, &job.project).map_err(|e| JobError::from_anyhow(&e))?;
    let mut out = BTreeMap::new();
    for (name, r) in job.spec.tool.inputs() {
        let resolved = match r {
            InputRef::Step { step } => {
                let dep = job
                    .depends_on
                    .iter()
                    .filter_map(|d| jobs.get_any(d).ok().flatten())
                    .find(|d| d.step == Some(*step as u32))
                    .ok_or_else(|| {
                        JobError::new(
                            "missing_resource",
                            format!("step {step} is not a dependency of this job"),
                        )
                    })?;
                let id = dep.result.as_ref().and_then(|r| r.outputs.first()).cloned().ok_or_else(|| {
                    JobError::new("missing_resource", format!("step {step} has no output")).retryable()
                })?;
                InputRef::Dataset { id, revision: None, name: None }
            }
            other => other.clone(),
        };
        let file = match resolved {
            InputRef::Dataset { id, revision, .. } => {
                let rec = store.get(&id).map_err(|_| {
                    JobError::new("missing_resource", format!("dataset {id} no longer exists"))
                })?;
                if let Some(rv) = revision
                    && rv != rec.revision
                {
                    return Err(JobError::new(
                        "missing_resource",
                        format!(
                            "{} changed after the job was submitted (revision {rv} → {})",
                            rec.name, rec.revision
                        ),
                    )
                    .action("Run the job again to use the current revision."));
                }
                let want_raster = job.spec.tool.raster_input(name);
                if want_raster != (rec.kind == DatasetKind::Raster) {
                    return Err(super::kind_error(&rec.name, want_raster));
                }
                if let Some(info) = &rec.raster {
                    // Raster blobs are immutable and content-addressed: read them in place.
                    let path = host.blobs().path(&info.sha256).map_err(|e| JobError::from_anyhow(&e))?;
                    out.insert(name.to_string(), LayerFile { path, layer: "raster".into(), label: rec.name });
                    continue;
                }
                let x = export::export(
                    store.as_ref(),
                    &host.blobs(),
                    &id,
                    Format::Gpkg,
                    &dir.join("inputs").join(name),
                    None,
                )
                .map_err(|e| JobError::from_anyhow(&e))?;
                let layer = first_layer(&x.path).map_err(|e| JobError::from_anyhow(&e))?;
                LayerFile { path: x.path, layer, label: rec.name }
            }
            InputRef::Public { logical_id, version } if job.spec.tool.raster_input(name) => {
                let (path, current, _) = public.raster(&logical_id).map_err(|e| {
                    JobError::new("offline_coverage", format!("{logical_id}: {e:#}"))
                        .action("Install a package or data set that contains this layer.")
                })?;
                if version.as_ref().is_some_and(|v| v != &current) {
                    return Err(JobError::new(
                        "missing_resource",
                        format!("{logical_id}: pinned version is not installed ({current} is)"),
                    ));
                }
                LayerFile {
                    path,
                    layer: "raster".into(),
                    label: public.title(&logical_id).unwrap_or(logical_id),
                }
            }
            InputRef::Public { logical_id, version } => {
                let (path, layer, current, _, _) = public.layer(&logical_id).map_err(|e| {
                    JobError::new("offline_coverage", format!("{logical_id}: {e:#}"))
                        .action("Install a package or data set that contains this layer.")
                })?;
                if version.as_ref().is_some_and(|v| v != &current) {
                    return Err(JobError::new(
                        "missing_resource",
                        format!(
                            "{logical_id}: pinned version {} is not installed ({current} is)",
                            version.unwrap_or_default()
                        ),
                    ));
                }
                LayerFile { path, layer, label: public.title(&logical_id).unwrap_or(logical_id) }
            }
            InputRef::Step { .. } => unreachable!("resolved above"),
        };
        out.insert(name.to_string(), file);
    }
    Ok(out)
}

fn first_layer(path: &Path) -> Result<String> {
    let ds = Dataset::open(path)?;
    Ok(ds.layer(0)?.name())
}

fn free_space(dir: &Path) -> Option<u64> {
    let c = std::ffi::CString::new(dir.to_string_lossy().as_bytes()).ok()?;
    // SAFETY: plain query on a NUL-terminated path.
    let v = unsafe { gdal_sys::VSIGetDiskFreeSpace(c.as_ptr()) };
    (v >= 0).then_some(v as u64)
}

/// Run one claimed job; Ok(None) when the lease was lost.
fn run_job(
    jobs: &dyn JobStore,
    host: &dyn JobHost,
    cfg: &RunnerConfig,
    job: &JobRecord,
    token: &str,
    dir: &Path,
    started: Instant,
) -> Result<Option<Outcome>> {
    let _ = std::fs::remove_dir_all(dir);
    // A retry supersedes earlier generations: their staging (e.g. of an interrupted run) goes now.
    if let Some(parent) = dir.parent()
        && let Ok(rd) = std::fs::read_dir(parent)
    {
        for e in rd.flatten() {
            if e.file_name().to_str().and_then(|n| n.parse::<i64>().ok()).is_some_and(|g| g < job.generation)
            {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    std::fs::create_dir_all(dir.join("out"))?;
    if let Some(free) = free_space(dir)
        && free < 256 << 20
    {
        return Ok(Some(Outcome::Failed(
            JobError::new(
                "disk_space",
                format!("only {} MB of disk space is free for scratch files", free >> 20),
            )
            .action("Free disk space and retry the job.")
            .retryable(),
        )));
    }
    let _ =
        jobs.progress(&job.id, token, &Progress { done: 0, total: None, stage: "preparing inputs".into() });
    let inputs = match stage_inputs(jobs, host, job, dir) {
        Ok(i) => i,
        Err(e) => return Ok(Some(Outcome::Failed(e))),
    };
    let resources = match resolve_resources(host, job) {
        Ok(r) => r,
        Err(e) => return Ok(Some(Outcome::Failed(e))),
    };
    let wj = WorkerJob {
        spec: job.spec.clone(),
        inputs,
        output_dir: dir.join("out"),
        scratch_budget: cfg.scratch_budget,
        resources,
    };
    std::fs::write(dir.join(JOB_FILE), serde_json::to_vec_pretty(&wj)?)?;
    let status = match supervise(jobs, host, cfg, job, token, dir)? {
        Supervised::LeaseLost => return Ok(None),
        Supervised::Killed => {
            return Ok(Some(Outcome::Cancelled(Some(
                JobError::new(
                    "cancelled",
                    format!(
                        "the worker did not stop within {} s and was stopped",
                        cfg.cancel_grace.as_secs()
                    ),
                )
                .retryable(),
            ))));
        }
        Supervised::OverBudget(used) => {
            return Ok(Some(Outcome::Failed(
                JobError::new(
                    "disk_space",
                    format!("the job used more than its scratch budget ({} MB)", used >> 20),
                )
                .action("Use a smaller area or coarser cells, or raise the scratch budget.")
                .retryable(),
            )));
        }
        Supervised::Done(s) => *s,
    };
    let out = match status {
        Status { ok: Some(o), .. } => o,
        Status { error: Some(e), .. } if e.code == "cancelled" => {
            return Ok(Some(Outcome::Cancelled(Some(e))));
        }
        Status { error: Some(e), .. } => return Ok(Some(Outcome::Failed(e))),
        _ => {
            return Ok(Some(Outcome::Failed(
                JobError::new("internal", "the worker returned no result").retryable(),
            )));
        }
    };
    let _ = jobs.progress(
        &job.id,
        token,
        &Progress { done: 0, total: None, stage: "registering the result".into() },
    );
    let store = host.store(&job.owner, &job.project)?;
    let name = output_name(job, &wj);
    let lineage = lineage_step(job, &wj, &out);
    let id = match register(store.as_ref(), &host.blobs(), &out, &name, lineage) {
        Ok(id) => id,
        Err(e) => return Ok(Some(Outcome::Failed(JobError::from_anyhow(&e)))),
    };
    if let Some(t) = result_time(jobs, store.as_ref(), job)
        && let Ok(mut rec) = store.get(&id)
    {
        rec.time = Some(t);
        let _ = store.update_record(&rec);
    }
    Ok(Some(Outcome::Succeeded(JobResult {
        outputs: vec![id],
        output_name: name,
        kind: out.kind.clone(),
        feature_count: out.feature_count,
        digest: out.digest.clone(),
        engine: analysis::engine_id(),
        working_crs: out.working_crs.clone(),
        stats: out.stats.clone(),
        warnings: out.warnings.clone(),
        seconds: (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    })))
}

enum Supervised {
    Done(Box<Status>),
    LeaseLost,
    Killed,
    OverBudget(u64),
}

enum Running {
    Child(Child),
    Thread(JoinHandle<Status>, Arc<AtomicBool>),
}

fn supervise(
    jobs: &dyn JobStore,
    host: &dyn JobHost,
    cfg: &RunnerConfig,
    job: &JobRecord,
    token: &str,
    dir: &Path,
) -> Result<Supervised> {
    let progress = Arc::new(Mutex::new(Progress { done: 0, total: None, stage: "starting".into() }));
    let mut running = match host.worker() {
        WorkerMode::InProcess => {
            let cancel = Arc::new(AtomicBool::new(false));
            let (p, c, d) = (progress.clone(), cancel.clone(), dir.to_path_buf());
            let h = std::thread::spawn(move || {
                worker::run_dir(
                    &d,
                    c,
                    Box::new(move |x: &Progress| *p.lock().unwrap_or_else(|e| e.into_inner()) = x.clone()),
                )
            });
            Running::Thread(h, cancel)
        }
        WorkerMode::Process { exe, args, env } => {
            let mut cmd = Command::new(exe);
            cmd.args(args)
                .envs(env)
                .arg(WORKER_FLAG)
                .arg(dir)
                .env("GDAL_CACHEMAX", job.class.cache_mb().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(std::fs::File::create(dir.join("worker.log"))?);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            let mut child = cmd.spawn().context("start the analysis worker")?;
            contain(&child);
            let stdout = child.stdout.take().expect("piped");
            let p = progress.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Ok(x) = serde_json::from_str::<Progress>(&line) {
                        *p.lock().unwrap_or_else(|e| e.into_inner()) = x;
                    }
                }
            });
            Running::Child(child)
        }
    };
    let (mut last_beat, mut last_progress, mut last_state, mut last_scratch) =
        (Instant::now(), Instant::now(), Instant::now(), Instant::now());
    let mut cancel_at: Option<Instant> = None;
    let mut over_budget: Option<u64> = None;
    let request_cancel = |running: &Running| {
        let _ = std::fs::write(dir.join(CANCEL_FILE), b"1");
        if let Running::Thread(_, c) = running {
            c.store(true, Ordering::Relaxed);
        }
    };
    loop {
        // Finished?
        let finished = match &mut running {
            Running::Child(c) => c.try_wait()?.is_some(),
            Running::Thread(h, _) => h.is_finished(),
        };
        if finished {
            let status = match running {
                Running::Child(_) => std::fs::read(dir.join(STATUS_FILE))
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Status>(&b).ok()),
                Running::Thread(h, _) => h.join().ok(),
            };
            if let Some(used) = over_budget {
                return Ok(Supervised::OverBudget(used));
            }
            return Ok(Supervised::Done(Box::new(
                status.unwrap_or(Status {
                    ok: None,
                    error: Some(
                        JobError::new("internal", "the analysis worker stopped without a result")
                            .retryable()
                            .action("Retry the job."),
                    ),
                }),
            )));
        }
        if last_progress.elapsed() >= Duration::from_secs(1) {
            last_progress = Instant::now();
            let p = progress.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if !jobs.progress(&job.id, token, &p)? {
                kill(&mut running);
                return Ok(Supervised::LeaseLost);
            }
            if let Ok(Some(j)) = jobs.get_any(&job.id) {
                host.changed(&j);
            }
        }
        if last_beat.elapsed() >= Duration::from_secs(cfg.heartbeat_secs) {
            last_beat = Instant::now();
            if !jobs.heartbeat(&job.id, token, cfg.lease_secs)? {
                kill(&mut running);
                return Ok(Supervised::LeaseLost);
            }
        }
        if cancel_at.is_none() && last_state.elapsed() >= Duration::from_millis(500) {
            last_state = Instant::now();
            if matches!(jobs.get_any(&job.id)?.map(|j| j.state), Some(JobState::CancelRequested)) {
                request_cancel(&running);
                cancel_at = Some(Instant::now());
            }
        }
        if over_budget.is_none() && last_scratch.elapsed() >= Duration::from_secs(2) {
            last_scratch = Instant::now();
            let used = dir_size(dir);
            if used > cfg.scratch_budget {
                over_budget = Some(used);
                request_cancel(&running);
                cancel_at.get_or_insert_with(Instant::now);
            }
        }
        if let Some(t) = cancel_at
            && t.elapsed() > cfg.cancel_grace
            && let Running::Child(_) = running
        {
            kill(&mut running);
            if let Some(used) = over_budget {
                return Ok(Supervised::OverBudget(used));
            }
            return Ok(Supervised::Killed);
        }
        wait_for_worker(&running);
    }
}

fn wait_for_worker(_running: &Running) {
    const INTERVAL_MS: u32 = 250;
    #[cfg(windows)]
    if let Running::Child(child) = _running {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::WAIT_FAILED, System::Threading::WaitForSingleObject};

        // SAFETY: the process handle is borrowed from a live Child for this synchronous call.
        // The next supervision pass still reaps the process and reads its status file.
        if unsafe { WaitForSingleObject(child.as_raw_handle(), INTERVAL_MS) } != WAIT_FAILED {
            return;
        }
    }
    std::thread::sleep(Duration::from_millis(u64::from(INTERVAL_MS)));
}

/// Windows: every worker joins one job object with kill-on-close, so workers end with the host
/// process (normal exit or crash) instead of running on as orphans.
#[cfg(windows)]
fn contain(child: &Child) {
    use std::{os::windows::io::AsRawHandle, sync::OnceLock};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| {
        // SAFETY: plain Win32 calls; the handle is kept for the life of the process on purpose
        // (closing it is what kills the workers).
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return 0;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            h as usize
        }
    });
    if job != 0 {
        // SAFETY: both handles are valid; failure leaves the worker uncontained, never unsafe.
        unsafe {
            AssignProcessToJobObject(job as _, child.as_raw_handle() as _);
        }
    }
}

#[cfg(not(windows))]
fn contain(_child: &Child) {}

fn kill(r: &mut Running) {
    if let Running::Child(c) = r {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn output_name(job: &JobRecord, wj: &WorkerJob) -> String {
    if let Some(n) = job.spec.options.output_name.as_ref().filter(|n| !n.trim().is_empty()) {
        return n.trim().chars().take(120).collect();
    }
    let primary = wj.inputs.values().next().map(|l| l.label.clone()).unwrap_or_default();
    let primary = job
        .spec
        .tool
        .inputs()
        .first()
        .and_then(|(n, _)| wj.inputs.get(*n))
        .map(|l| l.label.clone())
        .unwrap_or(primary);
    let list = |c: &[f64]| c.iter().map(|v| format!("{v}")).collect::<Vec<_>>().join(", ");
    match &job.spec.tool {
        analysis::ToolSpec::Isochrone { contours, mode, by_distance, .. } => {
            return format!(
                "Isochrones {} {} ({})",
                list(contours),
                if *by_distance { "km" } else { "min" },
                mode.label()
            );
        }
        analysis::ToolSpec::ServiceArea { contours, mode, by_distance, footprint_m, .. } => {
            let kind = if footprint_m.is_some() { "Catchment" } else { "Service area" };
            return format!(
                "{kind} {} {} ({})",
                list(contours),
                if *by_distance { "km" } else { "min" },
                mode.label()
            );
        }
        analysis::ToolSpec::PopulationMap { year, field, style } => {
            let y = year.map(|y| y.to_string()).unwrap_or_default();
            let s = match style {
                crate::location::population::PopStyle::Count => "per cell",
                crate::location::population::PopStyle::Density => "per km²",
            };
            return format!("Population {field} {y} ({s})").replace("  ", " ");
        }
        _ => {}
    }
    let tool = match &job.spec.tool {
        analysis::ToolSpec::Buffer { distance_m, .. } => format!("Buffer {distance_m} m"),
        analysis::ToolSpec::Kde { bandwidth_m, .. } => format!("Density ({bandwidth_m} m)"),
        t => match t.name() {
            "dissolve" => "Dissolve",
            "clip" => "Clip",
            "intersection" => "Intersection",
            "difference" => "Difference",
            "overlay" => "Overlay",
            "pointInPolygon" => "Points in polygons",
            "spatialJoin" => "Spatial join",
            "attributeJoin" => "Attribute join",
            "nearest" => "Nearest",
            "proximity" => "Proximity",
            "centroid" => "Centroids",
            "dbscan" => "Clusters",
            "odMatrix" => "Travel matrix",
            "population" => "Population",
            other => other,
        }
        .to_string(),
    };
    format!("{tool} of {primary}")
}

/// Validity time of a result: a time series has one row per date; a raster derived from dated
/// rasters keeps their date (a change result spans both dates).
fn result_time(jobs: &dyn JobStore, store: &dyn FeatureStore, job: &JobRecord) -> Option<TimeInfo> {
    use analysis::ToolSpec;
    if matches!(job.spec.tool, ToolSpec::TimeSeries { .. }) {
        return Some(TimeInfo {
            field: Some("date".into()),
            product: "derived".into(),
            label: Some("time series of imagery-based values".into()),
            ..Default::default()
        });
    }
    if !job.spec.tool.produces_raster() {
        return None;
    }
    let mut times: Vec<TimeInfo> = Vec::new();
    for (name, r) in job.spec.tool.inputs() {
        if !job.spec.tool.raster_input(name) {
            continue;
        }
        let id = match r {
            InputRef::Dataset { id, .. } => Some(id.clone()),
            InputRef::Step { step } => job
                .depends_on
                .iter()
                .filter_map(|d| jobs.get_any(d).ok().flatten())
                .find(|d| d.step == Some(*step as u32))
                .and_then(|d| d.result.and_then(|r| r.outputs.first().cloned())),
            InputRef::Public { .. } => None,
        };
        if let Some(t) = id.and_then(|id| store.get(&id).ok()).and_then(|rec| rec.time)
            && t.start.is_some()
        {
            times.push(t);
        }
    }
    let first = times.first()?.clone();
    if times.iter().all(|t| t.start == first.start && t.end == first.end) {
        return Some(TimeInfo {
            product: "derived".into(),
            label: Some(format!("{} of the source imagery", first.start.clone().unwrap_or_default())),
            issued: None,
            ..first
        });
    }
    let start = times.iter().filter_map(|t| t.start.clone()).min()?;
    let end = times.iter().filter_map(|t| t.end.clone().or(t.start.clone())).max()?;
    Some(TimeInfo {
        start: Some(start),
        end: Some(end),
        product: "derived".into(),
        label: Some(format!("derived from {} dated rasters", times.len())),
        ..Default::default()
    })
}

fn lineage_step(job: &JobRecord, wj: &WorkerJob, out: &RunOutput) -> LineageStep {
    let inputs: Vec<Value> = job
        .spec
        .tool
        .inputs()
        .iter()
        .map(|(name, r)| {
            let mut v = serde_json::to_value(r).unwrap_or(Value::Null);
            if let Some(o) = v.as_object_mut() {
                o.insert("input".into(), json!(name));
                if let Some(l) = wj.inputs.get(*name) {
                    o.insert("label".into(), json!(l.label));
                }
            }
            v
        })
        .collect();
    LineageStep::new(
        "analysis",
        json!({
            "job": job.id, "tool": job.spec.tool.name(), "generation": job.generation, "chain": job.chain, "step": job.step,
            "inputs": inputs, "spec": job.spec, "engine": analysis::engine_id(), "workingCrs": out.working_crs,
            "digest": out.digest, "stats": out.stats,
        }),
    )
}

/// Validate the worker's output and register it as a new dataset; returns its id.
pub fn register(
    store: &dyn FeatureStore,
    blobs: &Blobs,
    out: &RunOutput,
    name: &str,
    lineage: LineageStep,
) -> Result<String> {
    if out.kind == "raster" {
        let key = format!("{}|raster", out.path.to_string_lossy());
        let r = import::import(
            store,
            blobs,
            &ImportOptions { key, name: Some(name.into()), ..Default::default() },
            true,
        )?;
        let mut rec = r.dataset;
        rec.lineage = vec![lineage];
        store.update_record(&rec)?;
        return Ok(rec.id);
    }
    let ds = Dataset::open(&out.path)?;
    let mut layer = ds.layer_by_name(&out.layer)?;
    let info = crs::parse_user_crs(&out.crs)?;
    let mut rec = new_record(name, DatasetKind::Vector, &info, out.fields.clone());
    rec.geometry_type = out.geometry_type.clone();
    rec.lineage = vec![lineage];
    store.create_table(&rec)?;
    let res = (|| -> Result<()> {
        let mut batch = Vec::with_capacity(1000);
        let mut count = 0u64;
        let types: Vec<FieldDef> = out.fields.clone();
        for f in layer.features() {
            let wkb = match feature_geometry(&f) {
                Some(g) => {
                    if crate::geom::dim(g) > 0 && !g.is_valid() {
                        anyhow::bail!("result feature {} has an invalid geometry", count + 1);
                    }
                    Some(iso_wkb(g)?)
                }
                None => None,
            };
            let mut props = serde_json::Map::new();
            for (i, fd) in types.iter().enumerate() {
                props.insert(fd.name.clone(), feature_field(&f, i, fd.ty));
            }
            batch.push(NewFeature { fid: None, wkb, props });
            count += 1;
            if batch.len() >= 1000 {
                store.insert_staged(&rec, &batch)?;
                batch.clear();
            }
        }
        if !batch.is_empty() {
            store.insert_staged(&rec, &batch)?;
        }
        if count != out.feature_count {
            anyhow::bail!("the result has {count} features but the worker reported {}", out.feature_count);
        }
        store.register(&rec)
    })();
    if let Err(e) = res {
        let _ = store.drop_dataset(&rec.id);
        return Err(e);
    }
    Ok(rec.id)
}

/// Remove staging directories of finished generations: older generations always, succeeded and
/// cancelled jobs at once, failed jobs after `keep_failed`, unknown jobs always.
pub fn gc_staging(jobs: &dyn JobStore, staging: &Path, keep_failed: Duration) -> Result<u64> {
    let Ok(rd) = std::fs::read_dir(staging) else { return Ok(0) };
    let mut removed = 0;
    for e in rd.flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
        let Ok(id) = JobId::parse(&name) else { continue };
        let job = jobs.get_any(&id)?;
        let Ok(gens) = std::fs::read_dir(e.path()) else { continue };
        for g in gens.flatten() {
            let gen_no: i64 = g.file_name().to_str().and_then(|s| s.parse().ok()).unwrap_or(-1);
            let stale = match &job {
                None => true,
                Some(j) if gen_no < j.generation => true,
                Some(j) if gen_no == j.generation => match j.state {
                    JobState::Succeeded | JobState::Cancelled => true,
                    JobState::Failed => g
                        .metadata()
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > keep_failed),
                    _ => false,
                },
                Some(_) => false,
            };
            if stale && std::fs::remove_dir_all(g.path()).is_ok() {
                removed += 1;
            }
        }
        let _ = std::fs::remove_dir(e.path()); // only succeeds when empty
    }
    Ok(removed)
}
