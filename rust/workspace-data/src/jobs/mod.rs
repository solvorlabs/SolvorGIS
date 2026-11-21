//! Job backbone (Phase 3, decision 0018): typed jobs with a state machine, chains with explicit
//! dependencies, saved recipes, a store per target (SQLite on the desktop, PostgreSQL with
//! leases on hosted), a runner that stages inputs and supervises isolated worker processes, and
//! the worker entry point.
//!
//! States: `queued → running → succeeded | failed | cancelled`, with `cancel_requested` while a
//! running job is asked to stop. A job runs once its dependencies succeeded. When a dependency
//! fails or is cancelled, the queued jobs downstream are cancelled (`dependency_failed`) and
//! completed outputs stay usable. Retrying re-queues a job (and the dependents cancelled because
//! of it) with the next *generation*; each generation stages under its own directory.

#![allow(clippy::result_large_err)] // see analysis: `JobError` is a deliberate, failure-only payload

pub mod local;
#[cfg(feature = "postgres")]
pub mod pg;
pub mod runner;
pub mod worker;

use std::{collections::BTreeMap, fmt};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    analysis::{AnalysisSpec, InputRef, JobError, Progress, ToolSpec},
    model::DatasetKind,
    store::FeatureStore,
};

macro_rules! typed_id {
    ($name:ident, $prefix:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);
        impl $name {
            pub fn new() -> Self {
                Self(format!(concat!($prefix, "{}"), ulid::Ulid::generate().to_string().to_lowercase()))
            }
            /// Parse an identifier, refusing anything that is not `<prefix><26 base32 chars>`.
            pub fn parse(s: &str) -> Result<Self> {
                let ok = s
                    .strip_prefix($prefix)
                    .is_some_and(|r| r.len() == 26 && r.chars().all(|c| c.is_ascii_alphanumeric()));
                if !ok {
                    bail!(concat!("not a valid ", stringify!($name)));
                }
                Ok(Self(s.to_string()))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

typed_id!(JobId, "job_");
typed_id!(ChainId, "chain_");
typed_id!(RecipeId, "recipe_");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    CancelRequested,
    Cancelled,
    Failed,
    Succeeded,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::CancelRequested => "cancel_requested",
            JobState::Cancelled => "cancelled",
            JobState::Failed => "failed",
            JobState::Succeeded => "succeeded",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "queued" => JobState::Queued,
            "running" => JobState::Running,
            "cancel_requested" => JobState::CancelRequested,
            "cancelled" => JobState::Cancelled,
            "failed" => JobState::Failed,
            "succeeded" => JobState::Succeeded,
            other => bail!("unknown job state {other}"),
        })
    }
    pub fn terminal(self) -> bool {
        matches!(self, JobState::Cancelled | JobState::Failed | JobState::Succeeded)
    }
}

/// Slow jobs and interactive requests run in separate worker pools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobClass {
    Interactive,
    Slow,
}

impl JobClass {
    pub fn as_str(self) -> &'static str {
        match self {
            JobClass::Interactive => "interactive",
            JobClass::Slow => "slow",
        }
    }
    pub fn parse(s: &str) -> Self {
        if s == "slow" { JobClass::Slow } else { JobClass::Interactive }
    }
    /// GDAL block cache for the worker process (MB): the memory class.
    pub fn cache_mb(self) -> u32 {
        match self {
            JobClass::Interactive => 128,
            JobClass::Slow => 512,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobResult {
    /// Registered output dataset ids.
    pub outputs: Vec<String>,
    pub output_name: String,
    pub kind: String,
    pub feature_count: u64,
    pub digest: String,
    pub engine: String,
    pub working_crs: String,
    pub stats: Map<String, Value>,
    pub warnings: Vec<String>,
    pub seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobRecord {
    pub id: JobId,
    pub owner: String,
    pub project: String,
    pub chain: Option<ChainId>,
    pub step: Option<u32>,
    pub depends_on: Vec<JobId>,
    pub class: JobClass,
    pub state: JobState,
    pub spec: AnalysisSpec,
    pub progress: Progress,
    pub error: Option<JobError>,
    pub result: Option<JobResult>,
    pub generation: i64,
    pub attempts: i64,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainRecord {
    pub id: ChainId,
    pub owner: String,
    pub project: String,
    pub name: String,
    pub max_parallel: i64,
    pub created_at: String,
}

/// One job of a submission; `depends_on` are indexes into the same submission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewJob {
    pub spec: AnalysisSpec,
    pub class: JobClass,
    #[serde(default)]
    pub depends_on: Vec<usize>,
}

/// How a job ended.
#[derive(Debug, Clone)]
pub enum Outcome {
    Succeeded(JobResult),
    Failed(JobError),
    Cancelled(Option<JobError>),
}

/// A saved, reproducible chain: specs with pinned inputs and the engine they ran on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeDefinition {
    pub steps: Vec<NewJob>,
    pub max_parallel: i64,
    pub engine: String,
    /// Output digests of the run the recipe was saved from (step index → digest).
    #[serde(default)]
    pub digests: Vec<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeRecord {
    pub id: RecipeId,
    pub owner: String,
    pub project: String,
    pub name: String,
    pub definition: RecipeDefinition,
    pub created_at: String,
}

/// Persistent job state. Every mutation of a running job is fenced by its lease token.
pub trait JobStore: Send + Sync {
    fn submit(
        &self,
        owner: &str,
        project: &str,
        name: &str,
        max_parallel: i64,
        jobs: Vec<NewJob>,
    ) -> Result<(ChainRecord, Vec<JobRecord>)>;
    fn get(&self, owner: &str, id: &JobId) -> Result<JobRecord>;
    /// Any owner (runner and garbage collection only).
    fn get_any(&self, id: &JobId) -> Result<Option<JobRecord>>;
    fn list(&self, owner: &str, project: &str, limit: i64) -> Result<Vec<JobRecord>>;
    fn chain_jobs(&self, owner: &str, chain: &ChainId) -> Result<Vec<JobRecord>>;
    /// Claim the next runnable job of a class: dependencies succeeded, chain under its limit.
    fn claim(&self, worker: &str, class: JobClass, lease_secs: u64) -> Result<Option<(JobRecord, String)>>;
    fn heartbeat(&self, id: &JobId, token: &str, lease_secs: u64) -> Result<bool>;
    fn progress(&self, id: &JobId, token: &str, p: &Progress) -> Result<bool>;
    /// Commit the outcome only while holding the lease (returns false when it was lost).
    fn finish(&self, id: &JobId, token: &str, outcome: Outcome) -> Result<bool>;
    fn request_cancel(&self, owner: &str, id: &JobId) -> Result<JobRecord>;
    fn retry(&self, owner: &str, id: &JobId) -> Result<JobRecord>;
    /// Running jobs whose lease expired go back to the queue (or fail after `max_attempts`).
    fn reap_expired(&self, max_attempts: i64) -> Result<u64>;
    /// After a restart: jobs that were running are marked failed (`interrupted`, retryable).
    fn rehydrate(&self) -> Result<u64>;
    fn save_recipe(
        &self,
        owner: &str,
        project: &str,
        name: &str,
        def: &RecipeDefinition,
    ) -> Result<RecipeRecord>;
    fn recipes(&self, owner: &str, project: &str) -> Result<Vec<RecipeRecord>>;
    fn recipe(&self, owner: &str, id: &RecipeId) -> Result<RecipeRecord>;
    fn delete_recipe(&self, owner: &str, id: &RecipeId) -> Result<()>;
}

/// Error for "no such job" in a store (mapped to 404 by hosts).
#[derive(Debug, thiserror::Error)]
#[error("{0} not found")]
pub struct NotFound(pub String);

/// A public layer on this device: (GeoPackage path, layer, data-set version, feature count,
/// bounds [w, s, e, n]).
pub type PublicLayer = (std::path::PathBuf, String, String, u64, Option<[f64; 4]>);

/// The public data set a project resolves public inputs against.
pub trait PublicData {
    /// (GeoPackage path, layer, data-set version, feature count, bounds [w,s,e,n]).
    fn layer(&self, logical_id: &str) -> Result<PublicLayer>;
    /// Display title of the layer (for result names and messages).
    fn title(&self, _logical_id: &str) -> Option<String> {
        None
    }
    /// A public raster (elevation): (file, data-set version, vertical units).
    fn raster(&self, logical_id: &str) -> Result<(std::path::PathBuf, String, Option<String>)> {
        bail!("{logical_id} is not a raster in the installed data set")
    }
    /// The routing graph of the installed data set (Phase 6).
    fn routing(&self) -> Option<crate::location::routing::RoutingGraph> {
        None
    }
    /// The population product of the installed data set (Phase 6).
    fn population(&self) -> Option<crate::location::population::PopulationProduct> {
        None
    }
}

impl PublicData for solvor_gis_engine::dataset::DataSet {
    fn layer(&self, logical_id: &str) -> Result<PublicLayer> {
        let d = self.dataset(logical_id).ok_or_else(|| {
            anyhow::anyhow!("{logical_id} is not in data set {} {}", self.id(), self.version())
        })?;
        let rel = d["features"]["path"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("{logical_id} has no feature file (tiles only)"))?;
        let layer = d["features"]["layer"].as_str().unwrap_or_default().to_string();
        let (path, ..) =
            self.file(rel).ok_or_else(|| anyhow::anyhow!("{rel} is not available on this device"))?;
        let bounds = serde_json::from_value(d["bounds"].clone()).ok();
        Ok((path, layer, self.version().to_string(), d["featureCount"].as_u64().unwrap_or(0), bounds))
    }
    fn title(&self, logical_id: &str) -> Option<String> {
        self.dataset(logical_id).and_then(|d| d["title"].as_str()).map(str::to_string)
    }
    fn raster(&self, logical_id: &str) -> Result<(std::path::PathBuf, String, Option<String>)> {
        let d = self
            .dataset(logical_id)
            .ok_or_else(|| anyhow::anyhow!("{logical_id} is not in data set {}", self.id()))?;
        let rel =
            d["raster"]["path"].as_str().ok_or_else(|| anyhow::anyhow!("{logical_id} has no raster file"))?;
        let (path, ..) =
            self.file(rel).ok_or_else(|| anyhow::anyhow!("{rel} is not available on this device"))?;
        Ok((path, self.version().to_string(), d["raster"]["units"].as_str().map(str::to_string)))
    }
    fn routing(&self) -> Option<crate::location::routing::RoutingGraph> {
        crate::location::routing::graph_from_catalog(&self.catalog, &|rel| self.file(rel).map(|f| f.0))
    }
    fn population(&self) -> Option<crate::location::population::PopulationProduct> {
        crate::location::population::product_from_catalog(&self.catalog, &|rel| self.file(rel).map(|f| f.0))
    }
}

/// The error for a dataset of the wrong kind for an input.
pub fn kind_error(name: &str, want_raster: bool) -> JobError {
    if want_raster {
        JobError::new("invalid_input", format!("{name} is a vector layer; this input takes a raster"))
    } else {
        JobError::new("invalid_input", format!("{name} is a raster; this input takes a vector layer"))
    }
}

fn check_lists(tool: &ToolSpec) -> Result<(), JobError> {
    let n = match tool {
        ToolSpec::RasterCalc { inputs, .. }
        | ToolSpec::Mosaic { inputs, .. }
        | ToolSpec::WeightedOverlay { inputs, .. }
        | ToolSpec::TimeSeries { inputs, .. } => inputs.len(),
        _ => return Ok(()),
    };
    if n == 0 || n > crate::analysis::LETTERS.len() {
        return Err(JobError::new(
            "invalid_input",
            format!("give between 1 and {} rasters ({n} given)", crate::analysis::LETTERS.len()),
        ));
    }
    Ok(())
}

/// Pin inputs (current revision / data-set version) and pick the job class.
pub fn prepare(
    store: &dyn FeatureStore,
    public: &dyn PublicData,
    mut spec: AnalysisSpec,
    prior_steps: usize,
) -> Result<(AnalysisSpec, JobClass), JobError> {
    let mut features: u64 = 0;
    let mut cells: u64 = 0;
    let aoi = spec.options.aoi;
    let names: Vec<&'static str> = spec.tool.inputs().iter().map(|(n, _)| *n).collect();
    let wants: Vec<bool> = names.iter().map(|n| spec.tool.raster_input(n)).collect();
    check_lists(&spec.tool)?;
    let mut dates: Vec<Option<String>> = Vec::new();
    let mut public_units: Option<crate::analysis::VerticalUnits> = None;
    for (k, r) in spec.tool.inputs_mut().into_iter().enumerate() {
        let want_raster = wants[k];
        match r {
            InputRef::Dataset { id, revision, name } => {
                let rec = store.get(id).map_err(|_| {
                    JobError::new("missing_resource", format!("dataset {id} does not exist in this project"))
                })?;
                if want_raster != (rec.kind == DatasetKind::Raster) {
                    return Err(kind_error(&rec.name, want_raster));
                }
                if let Some(ri) = &rec.raster {
                    cells += (ri.width as u64) * (ri.height as u64) * ri.bands.max(1) as u64;
                }
                if want_raster {
                    dates.push(rec.time.as_ref().and_then(|t| t.start.clone()));
                }
                if revision.is_some_and(|v| v != rec.revision) {
                    return Err(JobError::new(
                        "missing_resource",
                        format!(
                            "{} is at revision {} (pinned {})",
                            rec.name,
                            rec.revision,
                            revision.unwrap_or_default()
                        ),
                    )
                    .action("Resolve the input: use the current revision, or restore the pinned one."));
                }
                *revision = Some(rec.revision);
                *name = Some(rec.name.clone());
                features += rec.feature_count.max(0) as u64;
            }
            InputRef::Public { logical_id, version } if want_raster => {
                let (_, current, units) = public.raster(logical_id).map_err(|e| {
                    JobError::new("invalid_input", format!("{logical_id}: {e:#}"))
                        .action("Choose a raster from the project or an elevation layer of the data set.")
                })?;
                if version.as_ref().is_some_and(|v| v != &current) {
                    return Err(JobError::new(
                        "missing_resource",
                        format!(
                            "{logical_id} is pinned to data-set version {} but {current} is installed",
                            version.clone().unwrap_or_default()
                        ),
                    ));
                }
                *version = Some(current);
                if let Some(u) = units.as_deref().and_then(crate::analysis::VerticalUnits::parse) {
                    public_units.get_or_insert(u);
                }
                dates.push(None);
            }
            InputRef::Public { logical_id, version } => {
                let (_, _, current, count, bounds) = public.layer(logical_id).map_err(|e| {
                    JobError::new("offline_coverage", format!("{logical_id}: {e:#}"))
                        .action("Install a package or data set that contains this layer.")
                })?;
                if let (Some(a), Some(b)) = (aoi, bounds)
                    && (a[0] > b[2] || a[2] < b[0] || a[1] > b[3] || a[3] < b[1])
                {
                    return Err(JobError::new(
                        "offline_coverage",
                        format!("the chosen area is outside the coverage of {logical_id} on this device"),
                    )
                    .action(
                        "Choose an area inside the installed data, or install a package that covers it.",
                    ));
                }
                if version.as_ref().is_some_and(|v| v != &current) {
                    return Err(JobError::new(
                        "missing_resource",
                        format!(
                            "{logical_id} is pinned to data-set version {} but {current} is installed",
                            version.clone().unwrap_or_default()
                        ),
                    )
                    .action("Resolve the input: use the installed version."));
                }
                *version = Some(current);
                features += count;
            }
            InputRef::Step { step } => {
                if *step >= prior_steps {
                    return Err(JobError::new(
                        "invalid_input",
                        format!("step {step} is not an earlier step of the chain"),
                    ));
                }
                if want_raster {
                    dates.push(None);
                }
            }
        }
    }
    if spec.tool.needs_routing() && public.routing().is_none() {
        return Err(JobError::new("offline_coverage", "the installed data set has no routing graph")
            .action("Download a package or data set that includes the routing graph."));
    }
    if spec.tool.needs_population() && public.population().is_none() {
        return Err(JobError::new("offline_coverage", "the installed data set has no population product")
            .action("Download a package or data set that includes WorldPop population."));
    }
    // A public DEM's documented vertical units are recorded in the spec (explicit and replayable).
    if spec.options.vertical_units.is_none() {
        spec.options.vertical_units = public_units;
    }
    if let ToolSpec::TimeSeries { dates: d, inputs, .. } = &mut spec.tool {
        // Dates given explicitly win; missing ones come from the datasets' validity time.
        let mut out = Vec::with_capacity(inputs.len());
        for i in 0..inputs.len() {
            out.push(d.get(i).cloned().flatten().or_else(|| dates.get(i).cloned().flatten()));
        }
        *d = out;
    }
    let heavy_grid = match &spec.tool {
        ToolSpec::Kde { cell_m, bandwidth_m, extent, .. } => {
            let cells = extent.map(|e| {
                let lat = ((e[1] + e[3]) / 2.0).to_radians();
                let w = (e[2] - e[0]).abs() * 111_320.0 * lat.cos();
                let h = (e[3] - e[1]).abs() * 110_574.0;
                (w / cell_m) * (h / cell_m)
            });
            cells.is_some_and(|c| c > 4.0e6) || *cell_m < 5.0 || *bandwidth_m / *cell_m > 200.0
        }
        _ => false,
    };
    // Rasters: more than 50 million band-cells go to the slow pool.
    let heavy_matrix = matches!(spec.tool, ToolSpec::OdMatrix { .. }) && features > 200;
    let class = if features > 50_000 || heavy_grid || heavy_matrix || cells > 50_000_000 {
        JobClass::Slow
    } else {
        JobClass::Interactive
    };
    Ok((spec, class))
}

/// Recipe from a finished chain: the steps with their pinned inputs, the engine and digests.
pub fn recipe_from_chain(jobs: &[JobRecord]) -> anyhow::Result<RecipeDefinition> {
    if jobs.is_empty() {
        anyhow::bail!("the chain has no jobs");
    }
    let index: BTreeMap<&JobId, usize> = jobs.iter().enumerate().map(|(i, j)| (&j.id, i)).collect();
    let steps = jobs
        .iter()
        .map(|j| NewJob {
            spec: j.spec.clone(),
            class: j.class,
            depends_on: j.depends_on.iter().filter_map(|d| index.get(d).copied()).collect(),
        })
        .collect();
    let engine = jobs
        .iter()
        .find_map(|j| j.result.as_ref().map(|r| r.engine.clone()))
        .unwrap_or_else(crate::analysis::engine_id);
    Ok(RecipeDefinition {
        steps,
        max_parallel: 1,
        engine,
        digests: jobs.iter().map(|j| j.result.as_ref().map(|r| r.digest.clone())).collect(),
    })
}

/// An input a recipe pins that is not available as pinned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unresolved {
    pub step: usize,
    pub input: String,
    pub message: String,
    /// Resolution key to send back (`"<step>.<input>"`) and the choices.
    pub key: String,
    pub choices: Vec<crate::analysis::Choice>,
}

/// Check a recipe against the project before replaying it. Resolutions map `"<step>.<input>"`
/// to `"current"` (use the current revision or installed version).
pub fn resolve_recipe(
    def: &RecipeDefinition,
    store: &dyn FeatureStore,
    public: &dyn PublicData,
    resolutions: &std::collections::BTreeMap<String, String>,
) -> (Vec<NewJob>, Vec<Unresolved>) {
    let mut out = Vec::new();
    let mut missing = Vec::new();
    for (si, step) in def.steps.iter().enumerate() {
        let mut job = step.clone();
        let names: Vec<&'static str> = step.spec.tool.inputs().iter().map(|(n, _)| *n).collect();
        for (r, name) in job.spec.tool.inputs_mut().into_iter().zip(names) {
            let key = format!("{si}.{name}");
            let use_current = resolutions.get(&key).is_some_and(|v| v == "current");
            match r {
                InputRef::Dataset { id, revision, name: label } => match store.get(id) {
                    Ok(rec) if Some(rec.revision) == *revision => {}
                    Ok(rec) if use_current => *revision = Some(rec.revision),
                    Ok(rec) => missing.push(Unresolved {
                        step: si,
                        input: name.into(),
                        message: format!(
                            "{} changed since the recipe was saved (revision {} → {})",
                            rec.name,
                            revision.unwrap_or_default(),
                            rec.revision
                        ),
                        key,
                        choices: vec![crate::analysis::Choice {
                            value: "current".into(),
                            label: format!("Use revision {}", rec.revision),
                        }],
                    }),
                    Err(_) => missing.push(Unresolved {
                        step: si,
                        input: name.into(),
                        message: format!(
                            "{} no longer exists in this project",
                            label.clone().unwrap_or_else(|| id.clone())
                        ),
                        key,
                        choices: vec![],
                    }),
                },
                InputRef::Public { logical_id, version } => match public.layer(logical_id) {
                    Ok((_, _, current, ..)) if Some(&current) == version.as_ref() => {}
                    Ok((_, _, current, ..)) if use_current => *version = Some(current),
                    Ok((_, _, current, ..)) => missing.push(Unresolved {
                        step: si,
                        input: name.into(),
                        message: format!(
                            "{logical_id}: the recipe used data-set version {}, {current} is installed",
                            version.clone().unwrap_or_default()
                        ),
                        key,
                        choices: vec![crate::analysis::Choice {
                            value: "current".into(),
                            label: format!("Use version {current}"),
                        }],
                    }),
                    Err(e) => missing.push(Unresolved {
                        step: si,
                        input: name.into(),
                        message: format!("{logical_id}: {e:#}"),
                        key,
                        choices: vec![],
                    }),
                },
                InputRef::Step { .. } => {}
            }
        }
        out.push(job);
    }
    (out, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_ids_round_trip_and_reject_foreign_values() {
        let id = JobId::new();
        assert!(id.as_str().starts_with("job_"));
        assert_eq!(JobId::parse(id.as_str()).unwrap(), id);
        assert!(JobId::parse("chain_01234567890123456789012345").is_err());
        assert!(JobId::parse("job_../../etc").is_err());
        assert!(JobState::parse("cancel_requested").unwrap() == JobState::CancelRequested);
        assert!(JobState::Succeeded.terminal() && !JobState::CancelRequested.terminal());
    }
}
