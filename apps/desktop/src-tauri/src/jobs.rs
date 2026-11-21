//! Desktop analysis jobs (Phase 3): a SQLite job store in the workspace, a runner whose workers
//! start this executable with `--analysis-worker` (isolated processes), and the commands the
//! shared workspace UI calls. On start, jobs that were running when the app closed are marked
//! failed (`interrupted`, retryable) and queued jobs resume.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use serde::Deserialize;
use serde_json::{Value, json};
use solvor_gis_engine::dataset::DataSet;
use solvor_workspace_data::{
    analysis::{AnalysisSpec, JobError, tools},
    blobs::Blobs,
    jobs::{
        ChainId, JobId, JobRecord, JobStore, NewJob, NotFound, PublicData, RecipeId,
        local::LocalJobStore,
        prepare, recipe_from_chain, resolve_recipe,
        runner::{JobHost, Runner, RunnerConfig, WorkerMode},
    },
    store::FeatureStore,
};
use tauri::{AppHandle, Emitter};

use crate::{
    userdata::UserData,
    workspace::{CommandError, LocalWorkspace},
};

const OWNER: &str = "local";

type Res<T> = Result<T, CommandError>;

struct Host {
    ud: Arc<UserData>,
    ws: Arc<LocalWorkspace>,
    app: AppHandle,
}

struct ActiveData(Arc<DataSet>);

impl PublicData for ActiveData {
    fn layer(&self, logical_id: &str) -> anyhow::Result<solvor_workspace_data::jobs::PublicLayer> {
        self.0.layer(logical_id)
    }
    fn title(&self, logical_id: &str) -> Option<String> {
        self.0.title(logical_id)
    }
    fn raster(&self, logical_id: &str) -> anyhow::Result<(PathBuf, String, Option<String>)> {
        self.0.raster(logical_id)
    }
    fn routing(&self) -> Option<solvor_workspace_data::location::routing::RoutingGraph> {
        self.0.routing()
    }
    fn population(&self) -> Option<solvor_workspace_data::location::population::PopulationProduct> {
        self.0.population()
    }
}

impl JobHost for Host {
    fn store(&self, _owner: &str, project: &str) -> anyhow::Result<Box<dyn FeatureStore>> {
        Ok(Box::new(self.ud.store(project)?))
    }
    fn blobs(&self) -> Blobs {
        self.ud.blobs.clone()
    }
    fn public(&self, _owner: &str, _project: &str) -> anyhow::Result<Box<dyn PublicData>> {
        let ds = self
            .ws
            .active_dataset()
            .ok_or_else(|| anyhow::anyhow!("no public data set is installed on this device"))?;
        Ok(Box::new(ActiveData(ds)))
    }
    fn staging(&self) -> PathBuf {
        self.ud.root.join("scratch").join("jobs")
    }
    fn worker(&self) -> WorkerMode {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("solvor-desktop"));
        WorkerMode::Process { exe, args: vec![], env: vec![] }
    }
    fn changed(&self, job: &JobRecord) {
        let _ = self.app.emit("job-changed", job);
    }
}

pub struct DesktopJobs {
    pub store: Arc<dyn JobStore>,
    runner: Runner,
}

/// Open the workspace job store, recover from an interrupted session and start the runner.
pub fn start(ws: Arc<LocalWorkspace>, app: AppHandle) -> anyhow::Result<DesktopJobs> {
    let ud = ws.ud.clone();
    let store: Arc<dyn JobStore> = Arc::new(LocalJobStore::open(&ud.root.join("jobs.sqlite"))?);
    let interrupted = store.rehydrate()?;
    if interrupted > 0 {
        eprintln!("jobs: {interrupted} job(s) were interrupted by the last shutdown and can be retried");
    }
    let host = Arc::new(Host { ud, ws, app });
    let runner = Runner::start(
        store.clone(),
        host,
        RunnerConfig { worker_name: "desktop".into(), ..Default::default() },
    );
    Ok(DesktopJobs { store, runner })
}

type J<'a> = tauri::State<'a, Arc<DesktopJobs>>;
type Ws<'a> = tauri::State<'a, Arc<LocalWorkspace>>;

fn code_of(code: &str) -> &'static str {
    match code {
        "missing_resource" => "missing_resource",
        "offline_coverage" => "offline_coverage",
        "invalid_crs" => "invalid_crs",
        "not_found" => "not_found",
        _ => "invalid_input",
    }
}

fn err(e: anyhow::Error) -> CommandError {
    if e.downcast_ref::<NotFound>().is_some() {
        return CommandError { code: "not_found", message: format!("{e:#}") };
    }
    if let Some(j) = e.downcast_ref::<JobError>() {
        let msg = match &j.action {
            Some(a) => format!("{}. {a}", j.message),
            None => j.message.clone(),
        };
        return CommandError { code: code_of(&j.code), message: msg };
    }
    CommandError { code: "invalid_input", message: format!("{e:#}") }
}

async fn run<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CommandError { code: "internal", message: e.to_string() })?
        .map_err(err)
}

fn val<T: serde::Serialize>(v: T) -> Res<Value> {
    serde_json::to_value(v).map_err(|e| CommandError { code: "internal", message: e.to_string() })
}

fn parse_job(id: &str) -> Res<JobId> {
    JobId::parse(id).map_err(|_| CommandError { code: "not_found", message: "no such job".into() })
}

#[tauri::command]
pub async fn jobs_tools() -> Res<Value> {
    Ok(json!({"tools": tools::catalogue(), "engine": solvor_workspace_data::analysis::ENGINE_VERSION}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepBody {
    pub spec: AnalysisSpec,
    #[serde(default)]
    pub depends_on: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitBody {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub max_parallel: Option<i64>,
    pub steps: Vec<StepBody>,
}

#[tauri::command]
pub async fn jobs_submit(jobs: J<'_>, ws: Ws<'_>, project_id: String, body: SubmitBody) -> Res<Value> {
    let (jobs, ws) = (jobs.inner().clone(), ws.inner().clone());
    let j2 = jobs.clone();
    let v = run(move || {
        let store = ws.ud.store(&project_id)?;
        let ds = ws
            .active_dataset()
            .ok_or_else(|| anyhow::anyhow!("no public data set is installed on this device"))?;
        if body.steps.is_empty() || body.steps.len() > 50 {
            anyhow::bail!("submit between 1 and 50 steps");
        }
        let name = body.name.clone().unwrap_or_else(|| body.steps[0].spec.tool.name().to_string());
        let mut new = Vec::new();
        for (i, s) in body.steps.into_iter().enumerate() {
            let (spec, class) =
                prepare(&store, &ActiveData(ds.clone()), s.spec, i).map_err(anyhow::Error::from)?;
            new.push(NewJob { spec, class, depends_on: s.depends_on });
        }
        j2.store.submit(OWNER, &project_id, &name, body.max_parallel.unwrap_or(2).clamp(1, 8), new)
    })
    .await?;
    jobs.runner.wake();
    Ok(json!({"chain": v.0, "jobs": v.1}))
}

#[tauri::command]
pub async fn jobs_list(jobs: J<'_>, project_id: String, limit: Option<i64>) -> Res<Value> {
    let jobs = jobs.inner().clone();
    let v = run(move || jobs.store.list(OWNER, &project_id, limit.unwrap_or(50))).await?;
    Ok(json!({"jobs": v}))
}

#[tauri::command]
pub async fn jobs_get(jobs: J<'_>, id: String) -> Res<Value> {
    let (jobs, id) = (jobs.inner().clone(), parse_job(&id)?);
    val(run(move || jobs.store.get(OWNER, &id)).await?)
}

#[tauri::command]
pub async fn jobs_cancel(jobs: J<'_>, id: String) -> Res<Value> {
    let (jobs, id) = (jobs.inner().clone(), parse_job(&id)?);
    let j2 = jobs.clone();
    let v = run(move || j2.store.request_cancel(OWNER, &id)).await?;
    jobs.runner.wake();
    val(v)
}

#[tauri::command]
pub async fn jobs_retry(jobs: J<'_>, id: String) -> Res<Value> {
    let (jobs, id) = (jobs.inner().clone(), parse_job(&id)?);
    let j2 = jobs.clone();
    let v = run(move || j2.store.retry(OWNER, &id)).await?;
    jobs.runner.wake();
    val(v)
}

#[tauri::command]
pub async fn jobs_chain(jobs: J<'_>, id: String) -> Res<Value> {
    let jobs = jobs.inner().clone();
    let id = ChainId::parse(&id)
        .map_err(|_| CommandError { code: "not_found", message: "no such chain".into() })?;
    let v = run(move || jobs.store.chain_jobs(OWNER, &id)).await?;
    Ok(json!({"jobs": v}))
}

#[tauri::command]
pub async fn recipes_list(jobs: J<'_>, project_id: String) -> Res<Value> {
    let jobs = jobs.inner().clone();
    let v = run(move || jobs.store.recipes(OWNER, &project_id)).await?;
    Ok(json!({"recipes": v}))
}

#[tauri::command]
pub async fn recipes_save(jobs: J<'_>, project_id: String, name: String, chain_id: String) -> Res<Value> {
    let jobs = jobs.inner().clone();
    let chain = ChainId::parse(&chain_id)
        .map_err(|_| CommandError { code: "invalid_input", message: "invalid chain id".into() })?;
    val(run(move || {
        let list = jobs.store.chain_jobs(OWNER, &chain)?;
        let def = recipe_from_chain(&list)?;
        jobs.store.save_recipe(OWNER, &project_id, name.trim(), &def)
    })
    .await?)
}

/// Replay a recipe: `{unresolved: [...]}` when inputs need a decision, else the submitted chain.
#[tauri::command]
pub async fn recipes_replay(
    jobs: J<'_>,
    ws: Ws<'_>,
    id: String,
    resolutions: Option<BTreeMap<String, String>>,
) -> Res<Value> {
    let (jobs, ws) = (jobs.inner().clone(), ws.inner().clone());
    let id = RecipeId::parse(&id)
        .map_err(|_| CommandError { code: "not_found", message: "no such recipe".into() })?;
    let j2 = jobs.clone();
    let v = run(move || {
        let r = j2.store.recipe(OWNER, &id)?;
        let store = ws.ud.store(&r.project)?;
        let ds = ws
            .active_dataset()
            .ok_or_else(|| anyhow::anyhow!("no public data set is installed on this device"))?;
        let (steps, missing) =
            resolve_recipe(&r.definition, &store, &ActiveData(ds), &resolutions.unwrap_or_default());
        if !missing.is_empty() {
            return Ok(json!({"unresolved": missing}));
        }
        let (chain, list) = j2.store.submit(
            OWNER,
            &r.project,
            &format!("{} (replay)", r.name),
            r.definition.max_parallel,
            steps,
        )?;
        let same = r.definition.engine == solvor_workspace_data::analysis::engine_id();
        Ok(json!({"chain": chain, "jobs": list, "expectedDigests": r.definition.digests, "sameEngine": same}))
    })
    .await?;
    jobs.runner.wake();
    Ok(v)
}

#[tauri::command]
pub async fn recipes_delete(jobs: J<'_>, id: String) -> Res<Value> {
    let jobs = jobs.inner().clone();
    let id = RecipeId::parse(&id)
        .map_err(|_| CommandError { code: "not_found", message: "no such recipe".into() })?;
    run(move || jobs.store.delete_recipe(OWNER, &id)).await?;
    Ok(json!({"deleted": true}))
}
