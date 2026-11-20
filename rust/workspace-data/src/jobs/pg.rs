//! Hosted job store on PostgreSQL (tables from web-api migration 0003).
//!
//! `claim` locks one runnable row with `FOR UPDATE SKIP LOCKED` inside a single statement (the
//! row lock lasts only that statement) and sets an expiring lease. Heartbeats run outside the
//! claim, and progress, finish and cancel acknowledgements all require the current lease token,
//! so a worker whose lease expired cannot commit. Synchronous like `PgStore`: call from a
//! blocking context.

use std::collections::BTreeSet;

use anyhow::{Result, anyhow, bail};
use sqlx::{PgPool, Row, postgres::PgRow};
use tokio::runtime::Handle;

use super::{
    ChainId, ChainRecord, JobClass, JobId, JobRecord, JobState, JobStore, NewJob, NotFound, Outcome,
    RecipeDefinition, RecipeId, RecipeRecord,
};
use crate::analysis::{JobError, Progress};

pub struct PgJobStore {
    pool: PgPool,
    rt: Handle,
}

const COLS: &str = "id, owner_id, project_id, chain_id, step, depends_on, class, state, spec, progress, error, result, generation, attempts,
  to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at,
  to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS started_at,
  to_char(finished_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS finished_at,
  to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS updated_at";

fn job(r: &PgRow) -> Result<JobRecord> {
    let j = |c: &str| -> Result<serde_json::Value> { Ok(r.try_get::<serde_json::Value, _>(c)?) };
    let oj =
        |c: &str| -> Result<Option<serde_json::Value>> { Ok(r.try_get::<Option<serde_json::Value>, _>(c)?) };
    Ok(JobRecord {
        id: JobId(r.try_get("id")?),
        owner: r.try_get("owner_id")?,
        project: r.try_get("project_id")?,
        chain: r.try_get::<Option<String>, _>("chain_id")?.map(ChainId),
        step: r.try_get::<Option<i32>, _>("step")?.map(|v| v as u32),
        depends_on: r.try_get::<Vec<String>, _>("depends_on")?.into_iter().map(JobId).collect(),
        class: JobClass::parse(&r.try_get::<String, _>("class")?),
        state: JobState::parse(&r.try_get::<String, _>("state")?)?,
        spec: serde_json::from_value(j("spec")?)?,
        progress: serde_json::from_value(j("progress")?).unwrap_or_default(),
        error: oj("error")?.map(serde_json::from_value).transpose()?,
        result: oj("result")?.map(serde_json::from_value).transpose()?,
        generation: r.try_get::<i32, _>("generation")? as i64,
        attempts: r.try_get::<i32, _>("attempts")? as i64,
        created_at: r.try_get("created_at")?,
        started_at: r.try_get("started_at")?,
        finished_at: r.try_get("finished_at")?,
        updated_at: r.try_get("updated_at")?,
    })
}

impl PgJobStore {
    pub fn new(pool: PgPool, rt: Handle) -> Self {
        Self { pool, rt }
    }

    fn run<T>(&self, f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        self.rt.block_on(f)
    }

    async fn load(pool: &PgPool, id: &str) -> Result<Option<JobRecord>> {
        let row = sqlx::query(&format!("SELECT {COLS} FROM jobs WHERE id = $1"))
            .bind(id)
            .fetch_optional(pool)
            .await?;
        row.as_ref().map(job).transpose()
    }

    /// Cancel queued jobs depending (transitively) on `id`.
    async fn cancel_dependents(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, id: &str) -> Result<()> {
        let err = serde_json::to_value(
            JobError::new("dependency_failed", "an earlier step did not succeed")
                .action("Retry the failed step; this step is retried with it."),
        )?;
        sqlx::query(
            "WITH RECURSIVE down(id) AS (
               SELECT j.id FROM jobs j WHERE $1 = ANY(j.depends_on)
               UNION SELECT j.id FROM jobs j JOIN down d ON d.id = ANY(j.depends_on))
             UPDATE jobs SET state = 'cancelled', error = $2, finished_at = now(), updated_at = now()
             WHERE id IN (SELECT id FROM down) AND state = 'queued'",
        )
        .bind(id)
        .bind(err)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

impl JobStore for PgJobStore {
    fn submit(
        &self,
        owner: &str,
        project: &str,
        name: &str,
        max_parallel: i64,
        jobs: Vec<NewJob>,
    ) -> Result<(ChainRecord, Vec<JobRecord>)> {
        if jobs.is_empty() {
            bail!("nothing to run");
        }
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let chain_id = ChainId::new();
            let created: String = sqlx::query_scalar(
                "INSERT INTO job_chains (id, owner_id, project_id, name, max_parallel) VALUES ($1, $2, $3, $4, $5)
                 RETURNING to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
            )
            .bind(&chain_id.0)
            .bind(owner)
            .bind(project)
            .bind(name)
            .bind(max_parallel.max(1) as i32)
            .fetch_one(&mut *tx)
            .await?;
            let ids: Vec<JobId> = jobs.iter().map(|_| JobId::new()).collect();
            for (i, j) in jobs.iter().enumerate() {
                if j.depends_on.iter().any(|&d| d >= i) {
                    bail!("step {i} may only depend on earlier steps");
                }
                let deps: Vec<String> = j.depends_on.iter().map(|&d| ids[d].0.clone()).collect();
                sqlx::query(
                    "INSERT INTO jobs (id, owner_id, project_id, chain_id, step, depends_on, class, state, spec, progress)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, 'queued', $8, $9)",
                )
                .bind(&ids[i].0)
                .bind(owner)
                .bind(project)
                .bind(&chain_id.0)
                .bind(i as i32)
                .bind(&deps)
                .bind(j.class.as_str())
                .bind(serde_json::to_value(&j.spec)?)
                .bind(serde_json::to_value(Progress { done: 0, total: None, stage: "queued".into() })?)
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await?;
            let mut recs = Vec::new();
            for id in &ids {
                recs.push(Self::load(&self.pool, &id.0).await?.ok_or_else(|| anyhow!("job vanished"))?);
            }
            Ok((
                ChainRecord { id: chain_id, owner: owner.into(), project: project.into(), name: name.into(), max_parallel: max_parallel.max(1), created_at: created },
                recs,
            ))
        })
    }

    fn get(&self, owner: &str, id: &JobId) -> Result<JobRecord> {
        match self.run(Self::load(&self.pool, &id.0))? {
            Some(j) if j.owner == owner => Ok(j),
            _ => Err(NotFound(format!("job {id}")).into()),
        }
    }

    fn get_any(&self, id: &JobId) -> Result<Option<JobRecord>> {
        self.run(Self::load(&self.pool, &id.0))
    }

    fn list(&self, owner: &str, project: &str, limit: i64) -> Result<Vec<JobRecord>> {
        self.run(async {
            let rows = sqlx::query(&format!("SELECT {COLS} FROM jobs WHERE owner_id = $1 AND project_id = $2 ORDER BY created_at DESC, step DESC LIMIT $3"))
                .bind(owner)
                .bind(project)
                .bind(limit.clamp(1, 1000))
                .fetch_all(&self.pool)
                .await?;
            rows.iter().map(job).collect()
        })
    }

    fn chain_jobs(&self, owner: &str, chain: &ChainId) -> Result<Vec<JobRecord>> {
        self.run(async {
            let rows = sqlx::query(&format!(
                "SELECT {COLS} FROM jobs WHERE owner_id = $1 AND chain_id = $2 ORDER BY step"
            ))
            .bind(owner)
            .bind(&chain.0)
            .fetch_all(&self.pool)
            .await?;
            rows.iter().map(job).collect()
        })
    }

    fn claim(&self, worker: &str, class: JobClass, lease_secs: u64) -> Result<Option<(JobRecord, String)>> {
        let token = ulid::Ulid::generate().to_string();
        self.run(async {
            let id: Option<String> = sqlx::query_scalar(
                "WITH c AS (
                   SELECT j.id FROM jobs j
                   WHERE j.state = 'queued' AND j.class = $1
                     AND NOT EXISTS (SELECT 1 FROM jobs d WHERE d.id = ANY(j.depends_on) AND d.state <> 'succeeded')
                     AND (j.chain_id IS NULL OR
                          (SELECT count(*) FROM jobs r WHERE r.chain_id = j.chain_id AND r.state IN ('running', 'cancel_requested'))
                          < (SELECT max_parallel FROM job_chains ch WHERE ch.id = j.chain_id))
                   ORDER BY j.created_at, j.step
                   LIMIT 1
                   FOR UPDATE OF j SKIP LOCKED)
                 UPDATE jobs SET state = 'running', lease_token = $2, lease_expires = now() + make_interval(secs => $3),
                        worker = $4, attempts = attempts + 1, started_at = COALESCE(started_at, now()), updated_at = now(), error = NULL
                 FROM c WHERE jobs.id = c.id RETURNING jobs.id",
            )
            .bind(class.as_str())
            .bind(&token)
            .bind(lease_secs as f64)
            .bind(worker)
            .fetch_optional(&self.pool)
            .await?;
            match id {
                Some(id) => Ok(Self::load(&self.pool, &id).await?.map(|j| (j, token.clone()))),
                None => Ok(None),
            }
        })
    }

    fn heartbeat(&self, id: &JobId, token: &str, lease_secs: u64) -> Result<bool> {
        self.run(async {
            let n = sqlx::query(
                "UPDATE jobs SET lease_expires = now() + make_interval(secs => $3), updated_at = now()
                 WHERE id = $1 AND lease_token = $2 AND state IN ('running', 'cancel_requested')",
            )
            .bind(&id.0)
            .bind(token)
            .bind(lease_secs as f64)
            .execute(&self.pool)
            .await?
            .rows_affected();
            Ok(n == 1)
        })
    }

    fn progress(&self, id: &JobId, token: &str, p: &Progress) -> Result<bool> {
        self.run(async {
            let n = sqlx::query("UPDATE jobs SET progress = $3, updated_at = now() WHERE id = $1 AND lease_token = $2 AND state IN ('running', 'cancel_requested')")
                .bind(&id.0)
                .bind(token)
                .bind(serde_json::to_value(p)?)
                .execute(&self.pool)
                .await?
                .rows_affected();
            Ok(n == 1)
        })
    }

    fn finish(&self, id: &JobId, token: &str, outcome: Outcome) -> Result<bool> {
        let (state, error, result) = match &outcome {
            Outcome::Succeeded(r) => ("succeeded", None, Some(serde_json::to_value(r)?)),
            Outcome::Failed(e) => ("failed", Some(serde_json::to_value(e)?), None),
            Outcome::Cancelled(e) => (
                "cancelled",
                Some(serde_json::to_value(e.clone().unwrap_or_else(JobError::cancelled))?),
                None,
            ),
        };
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let n = sqlx::query(
                "UPDATE jobs SET state = $3, error = $4, result = $5, lease_token = NULL, lease_expires = NULL, finished_at = now(), updated_at = now()
                 WHERE id = $1 AND lease_token = $2 AND state IN ('running', 'cancel_requested')",
            )
            .bind(&id.0)
            .bind(token)
            .bind(state)
            .bind(error)
            .bind(result)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if n == 1 && state != "succeeded" {
                Self::cancel_dependents(&mut tx, &id.0).await?;
            }
            tx.commit().await?;
            Ok(n == 1)
        })
    }

    fn request_cancel(&self, owner: &str, id: &JobId) -> Result<JobRecord> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let st: Option<String> = sqlx::query_scalar("SELECT state FROM jobs WHERE id = $1 AND owner_id = $2 FOR UPDATE")
                .bind(&id.0)
                .bind(owner)
                .fetch_optional(&mut *tx)
                .await?;
            match st.as_deref() {
                None => return Err(NotFound(format!("job {id}")).into()),
                Some("queued") => {
                    sqlx::query("UPDATE jobs SET state = 'cancelled', error = $2, finished_at = now(), updated_at = now() WHERE id = $1")
                        .bind(&id.0)
                        .bind(serde_json::to_value(JobError::cancelled())?)
                        .execute(&mut *tx)
                        .await?;
                    Self::cancel_dependents(&mut tx, &id.0).await?;
                }
                Some("running") => {
                    sqlx::query("UPDATE jobs SET state = 'cancel_requested', updated_at = now() WHERE id = $1").bind(&id.0).execute(&mut *tx).await?;
                }
                _ => {}
            }
            tx.commit().await?;
            Self::load(&self.pool, &id.0).await?.ok_or_else(|| anyhow!("job vanished"))
        })
    }

    fn retry(&self, owner: &str, id: &JobId) -> Result<JobRecord> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let st: Option<String> = sqlx::query_scalar("SELECT state FROM jobs WHERE id = $1 AND owner_id = $2 FOR UPDATE")
                .bind(&id.0)
                .bind(owner)
                .fetch_optional(&mut *tx)
                .await?;
            match st.as_deref() {
                None => return Err(NotFound(format!("job {id}")).into()),
                Some("failed" | "cancelled") => {}
                Some(s) => bail!("only failed or cancelled jobs can be retried (this one is {s})"),
            }
            let mut todo = vec![id.0.clone()];
            let mut seen = BTreeSet::new();
            let queued = serde_json::to_value(Progress { done: 0, total: None, stage: "queued".into() })?;
            while let Some(cur) = todo.pop() {
                if !seen.insert(cur.clone()) {
                    continue;
                }
                sqlx::query(
                    "UPDATE jobs SET state = 'queued', error = NULL, result = NULL, generation = generation + 1, attempts = 0,
                     progress = $2, finished_at = NULL, updated_at = now() WHERE id = $1",
                )
                .bind(&cur)
                .bind(&queued)
                .execute(&mut *tx)
                .await?;
                let deps: Vec<String> = sqlx::query_scalar(
                    "SELECT id FROM jobs WHERE state = 'cancelled' AND $1 = ANY(depends_on) AND error->>'code' = 'dependency_failed'",
                )
                .bind(&cur)
                .fetch_all(&mut *tx)
                .await?;
                todo.extend(deps);
            }
            tx.commit().await?;
            Self::load(&self.pool, &id.0).await?.ok_or_else(|| anyhow!("job vanished"))
        })
    }

    fn reap_expired(&self, max_attempts: i64) -> Result<u64> {
        let lost = serde_json::to_value(
            JobError::new("interrupted", "the worker stopped responding")
                .retryable()
                .action("Retry the job."),
        )?;
        self.run(async {
            let a = sqlx::query(
                "UPDATE jobs SET state = 'cancelled', lease_token = NULL, finished_at = now(), updated_at = now(), error = $1
                 WHERE state = 'cancel_requested' AND lease_expires < now()",
            )
            .bind(serde_json::to_value(JobError::cancelled())?)
            .execute(&self.pool)
            .await?
            .rows_affected();
            let b = sqlx::query(
                "UPDATE jobs SET state = CASE WHEN attempts >= $1 THEN 'failed' ELSE 'queued' END,
                   error = CASE WHEN attempts >= $1 THEN $2 ELSE NULL END,
                   finished_at = CASE WHEN attempts >= $1 THEN now() ELSE NULL END,
                   lease_token = NULL, updated_at = now()
                 WHERE state = 'running' AND lease_expires < now()",
            )
            .bind(max_attempts as i32)
            .bind(lost)
            .execute(&self.pool)
            .await?
            .rows_affected();
            Ok(a + b)
        })
    }

    fn rehydrate(&self) -> Result<u64> {
        // Hosted workers recover through lease expiry (`reap_expired`), not on start-up: other
        // API instances may be running jobs right now.
        Ok(0)
    }

    fn save_recipe(
        &self,
        owner: &str,
        project: &str,
        name: &str,
        def: &RecipeDefinition,
    ) -> Result<RecipeRecord> {
        let id = RecipeId::new();
        self.run(async {
            let created: String = sqlx::query_scalar(
                "INSERT INTO job_recipes (id, owner_id, project_id, name, definition) VALUES ($1, $2, $3, $4, $5)
                 RETURNING to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
            )
            .bind(&id.0)
            .bind(owner)
            .bind(project)
            .bind(name)
            .bind(serde_json::to_value(def)?)
            .fetch_one(&self.pool)
            .await?;
            Ok(RecipeRecord { id: id.clone(), owner: owner.into(), project: project.into(), name: name.into(), definition: def.clone(), created_at: created })
        })
    }

    fn recipes(&self, owner: &str, project: &str) -> Result<Vec<RecipeRecord>> {
        self.run(async {
            let rows = sqlx::query(
                "SELECT id, project_id, name, definition, to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at
                 FROM job_recipes WHERE owner_id = $1 AND project_id = $2 ORDER BY created_at DESC",
            )
            .bind(owner)
            .bind(project)
            .fetch_all(&self.pool)
            .await?;
            rows.iter()
                .map(|r| {
                    Ok(RecipeRecord {
                        id: RecipeId(r.try_get("id")?),
                        owner: owner.into(),
                        project: r.try_get("project_id")?,
                        name: r.try_get("name")?,
                        definition: serde_json::from_value(r.try_get("definition")?)?,
                        created_at: r.try_get("created_at")?,
                    })
                })
                .collect()
        })
    }

    fn recipe(&self, owner: &str, id: &RecipeId) -> Result<RecipeRecord> {
        self.run(async {
            let r = sqlx::query(
                "SELECT project_id, name, definition, to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at
                 FROM job_recipes WHERE id = $1 AND owner_id = $2",
            )
            .bind(&id.0)
            .bind(owner)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| NotFound(format!("recipe {id}")))?;
            Ok(RecipeRecord {
                id: id.clone(),
                owner: owner.into(),
                project: r.try_get("project_id")?,
                name: r.try_get("name")?,
                definition: serde_json::from_value(r.try_get("definition")?)?,
                created_at: r.try_get("created_at")?,
            })
        })
    }

    fn delete_recipe(&self, owner: &str, id: &RecipeId) -> Result<()> {
        self.run(async {
            let n = sqlx::query("DELETE FROM job_recipes WHERE id = $1 AND owner_id = $2")
                .bind(&id.0)
                .bind(owner)
                .execute(&self.pool)
                .await?
                .rows_affected();
            if n == 0 {
                return Err(NotFound(format!("recipe {id}")).into());
            }
            Ok(())
        })
    }
}
