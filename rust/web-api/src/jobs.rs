//! Hosted analysis jobs (Phase 3): submission, history, cancel / retry, chains and recipes.
//!
//!   GET  /api/v1/tools                                     tool catalogue (no auth)
//!   GET|POST /api/v1/projects/{pid}/jobs                   history / submit a job, batch or chain
//!   GET  /api/v1/jobs/{id}    POST /api/v1/jobs/{id}/cancel | /retry
//!   GET  /api/v1/chains/{id}
//!   GET|POST /api/v1/projects/{pid}/recipes                saved recipes / save a chain as one
//!   POST /api/v1/recipes/{id}/replay   DELETE /api/v1/recipes/{id}
//!
//! Workers run inside this process's runner threads but execute every analysis in a child
//! process (this executable with `--analysis-worker`), so a stuck native call can be killed and
//! the API stays responsive.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::{Value, json};
use solvor_gis_engine::dataset::DataSet;
use solvor_workspace_data::{
    analysis::{AnalysisSpec, JobError, tools},
    blobs::Blobs,
    jobs::{
        ChainId, JobId, JobStore, NewJob, NotFound, PublicData, RecipeId,
        pg::PgJobStore,
        prepare, resolve_recipe,
        runner::{JobHost, Runner, RunnerConfig, WorkerMode},
    },
    store::{FeatureStore, pg::PgStore},
};

use crate::{
    Shared,
    auth::AuthUser,
    error::{ApiError, ApiResult},
};

/// Runner host for the hosted API.
pub struct HostedJobs {
    pub db: sqlx::PgPool,
    pub rt: tokio::runtime::Handle,
    pub dataset: Arc<DataSet>,
    pub files: PathBuf,
    pub worker_exe: PathBuf,
}

struct PublicRef(Arc<DataSet>);

impl PublicData for PublicRef {
    fn layer(&self, logical_id: &str) -> anyhow::Result<solvor_workspace_data::jobs::PublicLayer> {
        self.0.layer(logical_id)
    }
    fn title(&self, logical_id: &str) -> Option<String> {
        self.0.title(logical_id)
    }
    fn raster(&self, logical_id: &str) -> anyhow::Result<(std::path::PathBuf, String, Option<String>)> {
        self.0.raster(logical_id)
    }
    fn routing(&self) -> Option<solvor_workspace_data::location::routing::RoutingGraph> {
        self.0.routing()
    }
    fn population(&self) -> Option<solvor_workspace_data::location::population::PopulationProduct> {
        self.0.population()
    }
}

impl JobHost for HostedJobs {
    fn store(&self, owner: &str, project: &str) -> anyhow::Result<Box<dyn FeatureStore>> {
        Ok(Box::new(PgStore::new(self.db.clone(), self.rt.clone(), owner, Some(project))))
    }
    fn blobs(&self) -> Blobs {
        Blobs::new(self.files.join("blobs"))
    }
    fn public(&self, _owner: &str, _project: &str) -> anyhow::Result<Box<dyn PublicData>> {
        Ok(Box::new(PublicRef(self.dataset.clone())))
    }
    fn staging(&self) -> PathBuf {
        self.files.join("staging")
    }
    fn worker(&self) -> WorkerMode {
        WorkerMode::Process { exe: self.worker_exe.clone(), args: vec![], env: vec![] }
    }
}

/// The job store and (when enabled) a running runner.
pub struct Jobs {
    pub store: Arc<dyn JobStore>,
    pub runner: Option<Runner>,
}

impl Jobs {
    pub fn start(
        state_cfg: &crate::Config,
        db: &sqlx::PgPool,
        dataset: &Arc<DataSet>,
    ) -> anyhow::Result<Self> {
        let rt = tokio::runtime::Handle::current();
        let store: Arc<dyn JobStore> = Arc::new(PgJobStore::new(db.clone(), rt.clone()));
        let cfg = &state_cfg.jobs;
        if !cfg.enabled {
            return Ok(Self { store, runner: None });
        }
        let files = match state_cfg.files_root() {
            Ok(f) => f,
            Err(e) => {
                eprintln!("jobs: runner disabled (no file storage for scratch): {e:#}");
                return Ok(Self { store, runner: None });
            }
        };
        std::fs::create_dir_all(files.join("staging"))?;
        let worker_exe = match std::env::var_os("SOLVOR_WORKER_EXE") {
            Some(p) => PathBuf::from(p),
            None => std::env::current_exe()?,
        };
        let host = Arc::new(HostedJobs { db: db.clone(), rt, dataset: dataset.clone(), files, worker_exe });
        let runner = Runner::start(
            store.clone(),
            host,
            RunnerConfig {
                interactive_workers: cfg.interactive_workers,
                slow_workers: cfg.slow_workers,
                lease_secs: cfg.lease_secs,
                cancel_grace: std::time::Duration::from_secs(cfg.cancel_grace_secs),
                scratch_budget: cfg.scratch_budget_mb << 20,
                ..Default::default()
            },
        );
        Ok(Self { store, runner: Some(runner) })
    }

    fn wake(&self) {
        if let Some(r) = &self.runner {
            r.wake();
        }
    }
}

fn job_error(e: JobError) -> ApiError {
    let (status, code) = match e.code.as_str() {
        "missing_resource" => (StatusCode::CONFLICT, "missing_resource"),
        "offline_coverage" => (StatusCode::UNPROCESSABLE_ENTITY, "offline_coverage"),
        "invalid_crs" => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_crs"),
        _ => (StatusCode::BAD_REQUEST, "invalid_input"),
    };
    let mut a = ApiError::new(status, code, e.message);
    if let Some(x) = e.action {
        a = a.action(x);
    }
    a
}

fn classify(e: anyhow::Error) -> ApiError {
    if e.downcast_ref::<NotFound>().is_some() {
        return ApiError::not_found();
    }
    if let Some(j) = e.downcast_ref::<JobError>() {
        return job_error(j.clone());
    }
    ApiError::bad_request(format!("{e:#}"))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(ApiError::internal)?.map_err(classify)
}

async fn owned(state: &Shared, user: &AuthUser, pid: &str) -> ApiResult<()> {
    let ok: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM projects WHERE id = $1 AND owner_id = $2")
        .bind(pid)
        .bind(&user.id)
        .fetch_optional(&state.db)
        .await?;
    ok.map(|_| ()).ok_or_else(ApiError::not_found)
}

fn job_id(s: &str) -> ApiResult<JobId> {
    JobId::parse(s).map_err(|_| ApiError::not_found())
}

pub async fn catalogue() -> Json<Value> {
    Json(json!({"tools": tools::catalogue(), "engine": solvor_workspace_data::analysis::ENGINE_VERSION}))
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

fn prepare_steps(
    store: &dyn FeatureStore,
    public: &dyn PublicData,
    steps: Vec<StepBody>,
) -> anyhow::Result<Vec<NewJob>> {
    if steps.is_empty() || steps.len() > 50 {
        anyhow::bail!("submit between 1 and 50 steps");
    }
    let mut out = Vec::new();
    for (i, s) in steps.into_iter().enumerate() {
        let (spec, class) = prepare(store, public, s.spec, i).map_err(anyhow::Error::from)?;
        out.push(NewJob { spec, class, depends_on: s.depends_on });
    }
    Ok(out)
}

pub async fn submit(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(body): Json<SubmitBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    owned(&state, &user, &pid).await?;
    // Per-user limit on queued and running jobs (the shared workers stay available to everyone).
    let (active,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM jobs WHERE owner_id = $1 AND state IN ('queued', 'running', 'cancel_requested')",
    )
    .bind(&user.id)
    .fetch_one(&state.db)
    .await?;
    let max = state.config.quotas.active_jobs_per_user;
    if active + body.steps.len() as i64 > max {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "quota_exceeded",
            format!("you have {active} analysis jobs waiting or running; the limit is {max} at a time"),
        )
        .action("Wait for running jobs to finish, or cancel some, then submit again."));
    }
    let (db, ds, jobs) = (state.db.clone(), state.dataset.clone(), state.jobs.store.clone());
    let rt = tokio::runtime::Handle::current();
    let (owner, p) = (user.id.clone(), pid.clone());
    let res = blocking(move || {
        let store = PgStore::new(db, rt, &owner, Some(&p));
        let name = body.name.clone().unwrap_or_else(|| {
            body.steps.first().map(|s| s.spec.tool.name().to_string()).unwrap_or_default()
        });
        let max = body.max_parallel.unwrap_or(2).clamp(1, 8);
        let new = prepare_steps(&store, &PublicRef(ds), body.steps)?;
        jobs.submit(&owner, &p, &name, max, new)
    })
    .await?;
    state.jobs.wake();
    Ok((StatusCode::CREATED, Json(json!({"chain": res.0, "jobs": res.1}))))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub limit: Option<i64>,
}

pub async fn list(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let jobs = state.jobs.store.clone();
    let v = blocking(move || jobs.list(&user.id, &pid, q.limit.unwrap_or(50))).await?;
    Ok(Json(json!({"jobs": v})))
}

pub async fn get(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = job_id(&id)?;
    let jobs = state.jobs.store.clone();
    let v = blocking(move || jobs.get(&user.id, &id)).await?;
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn cancel(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = job_id(&id)?;
    let jobs = state.jobs.store.clone();
    let v = blocking(move || jobs.request_cancel(&user.id, &id)).await?;
    state.jobs.wake();
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn retry(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = job_id(&id)?;
    let jobs = state.jobs.store.clone();
    let v = blocking(move || jobs.retry(&user.id, &id)).await?;
    state.jobs.wake();
    Ok(Json(serde_json::to_value(v).map_err(ApiError::internal)?))
}

pub async fn chain(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = ChainId::parse(&id).map_err(|_| ApiError::not_found())?;
    let jobs = state.jobs.store.clone();
    let v = blocking(move || jobs.chain_jobs(&user.id, &id)).await?;
    if v.is_empty() {
        return Err(ApiError::not_found());
    }
    Ok(Json(json!({"jobs": v})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRecipe {
    pub name: String,
    pub chain_id: String,
}

pub async fn save_recipe(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
    Json(b): Json<SaveRecipe>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    owned(&state, &user, &pid).await?;
    let chain = ChainId::parse(&b.chain_id).map_err(|_| ApiError::bad_request("invalid chain id"))?;
    let jobs = state.jobs.store.clone();
    let v = blocking(move || {
        let list = jobs.chain_jobs(&user.id, &chain)?;
        if list.iter().any(|j| j.project != pid) {
            anyhow::bail!("the chain belongs to another project");
        }
        let def = solvor_workspace_data::jobs::recipe_from_chain(&list)?;
        jobs.save_recipe(&user.id, &pid, b.name.trim(), &def)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(serde_json::to_value(v).map_err(ApiError::internal)?)))
}

pub async fn recipes(
    State(state): State<Shared>,
    user: AuthUser,
    Path(pid): Path<String>,
) -> ApiResult<Json<Value>> {
    owned(&state, &user, &pid).await?;
    let jobs = state.jobs.store.clone();
    let v = blocking(move || jobs.recipes(&user.id, &pid)).await?;
    Ok(Json(json!({"recipes": v})))
}

#[derive(Deserialize, Default)]
pub struct ReplayBody {
    #[serde(default)]
    pub resolutions: BTreeMap<String, String>,
}

pub async fn replay(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(b): Json<ReplayBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let id = RecipeId::parse(&id).map_err(|_| ApiError::not_found())?;
    let (db, ds, jobs) = (state.db.clone(), state.dataset.clone(), state.jobs.store.clone());
    let rt = tokio::runtime::Handle::current();
    let v = blocking(move || {
        let r = jobs.recipe(&user.id, &id)?;
        let store = PgStore::new(db, rt, &user.id, Some(&r.project));
        let (steps, missing) = resolve_recipe(&r.definition, &store, &PublicRef(ds), &b.resolutions);
        if !missing.is_empty() {
            return Ok(Err(missing));
        }
        let (chain, list) = jobs.submit(
            &user.id,
            &r.project,
            &format!("{} (replay)", r.name),
            r.definition.max_parallel,
            steps,
        )?;
        Ok(Ok((chain, list, r.definition.digests.clone(), r.definition.engine.clone())))
    })
    .await?;
    match v {
        Err(missing) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "missing_resource",
            format!("{} input(s) need a decision before the recipe can run", missing.len()),
        )
        .action("Choose how to resolve each input and replay again.")
        .with_detail(json!({"unresolved": missing}))),
        Ok((chain, list, digests, engine)) => {
            state.jobs.wake();
            let same_engine = engine == solvor_workspace_data::analysis::engine_id();
            Ok((
                StatusCode::CREATED,
                Json(
                    json!({"chain": chain, "jobs": list, "expectedDigests": digests, "sameEngine": same_engine}),
                ),
            ))
        }
    }
}

pub async fn delete_recipe(
    State(state): State<Shared>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = RecipeId::parse(&id).map_err(|_| ApiError::not_found())?;
    let jobs = state.jobs.store.clone();
    blocking(move || jobs.delete_recipe(&user.id, &id)).await?;
    Ok(StatusCode::NO_CONTENT)
}
