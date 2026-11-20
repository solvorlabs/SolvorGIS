//! Desktop job store: one SQLite file per workspace (`jobs.sqlite`).

use std::{collections::BTreeSet, path::Path, sync::Mutex};

use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::{
    ChainId, ChainRecord, JobClass, JobId, JobRecord, JobState, JobStore, NewJob, NotFound, Outcome,
    RecipeDefinition, RecipeId, RecipeRecord,
};
use crate::{
    analysis::{JobError, Progress},
    model::now,
};

pub struct LocalJobStore {
    db: Mutex<Connection>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS jobs (
  id TEXT PRIMARY KEY, owner TEXT NOT NULL, project TEXT NOT NULL, chain TEXT, step INTEGER,
  depends_on TEXT NOT NULL DEFAULT '[]', class TEXT NOT NULL, state TEXT NOT NULL, spec TEXT NOT NULL,
  progress TEXT NOT NULL DEFAULT '{}', error TEXT, result TEXT, generation INTEGER NOT NULL DEFAULT 1,
  attempts INTEGER NOT NULL DEFAULT 0, lease_token TEXT, lease_expires INTEGER, worker TEXT,
  created_at TEXT NOT NULL, started_at TEXT, finished_at TEXT, updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS jobs_project ON jobs(owner, project, created_at);
CREATE INDEX IF NOT EXISTS jobs_queue ON jobs(state, class, created_at);
CREATE TABLE IF NOT EXISTS chains (id TEXT PRIMARY KEY, owner TEXT NOT NULL, project TEXT NOT NULL, name TEXT NOT NULL,
  max_parallel INTEGER NOT NULL, created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS recipes (id TEXT PRIMARY KEY, owner TEXT NOT NULL, project TEXT NOT NULL, name TEXT NOT NULL,
  definition TEXT NOT NULL, created_at TEXT NOT NULL);
";

fn ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

const COLS: &str = "id, owner, project, chain, step, depends_on, class, state, spec, progress, error, result, generation, attempts, created_at, started_at, finished_at, updated_at";

fn bad(i: usize, e: impl std::error::Error + Send + Sync + 'static) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e))
}

fn col<T: serde::de::DeserializeOwned>(r: &Row, i: usize) -> rusqlite::Result<T> {
    let s: String = r.get(i)?;
    serde_json::from_str(&s).map_err(|e| bad(i, e))
}

fn opt_col<T: serde::de::DeserializeOwned>(r: &Row, i: usize) -> rusqlite::Result<Option<T>> {
    let s: Option<String> = r.get(i)?;
    s.map(|s| serde_json::from_str(&s).map_err(|e| bad(i, e))).transpose()
}

fn row_job(r: &Row) -> rusqlite::Result<JobRecord> {
    Ok(JobRecord {
        id: JobId(r.get(0)?),
        owner: r.get(1)?,
        project: r.get(2)?,
        chain: r.get::<_, Option<String>>(3)?.map(ChainId),
        step: r.get::<_, Option<i64>>(4)?.map(|v| v as u32),
        depends_on: col(r, 5)?,
        class: JobClass::parse(&r.get::<_, String>(6)?),
        state: JobState::parse(&r.get::<_, String>(7)?)
            .map_err(|e| bad(7, std::io::Error::other(e.to_string())))?,
        spec: col(r, 8)?,
        progress: col(r, 9).unwrap_or_default(),
        error: opt_col(r, 10)?,
        result: opt_col(r, 11)?,
        generation: r.get(12)?,
        attempts: r.get(13)?,
        created_at: r.get(14)?,
        started_at: r.get(15)?,
        finished_at: r.get(16)?,
        updated_at: r.get(17)?,
    })
}

impl LocalJobStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let c = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "busy_timeout", 5000)?;
        c.execute_batch(SCHEMA)?;
        Ok(Self { db: Mutex::new(c) })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn load(c: &Connection, id: &str) -> Result<Option<JobRecord>> {
        Ok(c.query_row(&format!("SELECT {COLS} FROM jobs WHERE id = ?1"), [id], row_job).optional()?)
    }

    /// Cancel queued jobs that depend (transitively) on `id`.
    fn cancel_dependents(c: &Connection, id: &str) -> Result<()> {
        let mut frontier = vec![id.to_string()];
        let err = serde_json::to_string(
            &JobError::new("dependency_failed", "an earlier step did not succeed")
                .action("Retry the failed step; this step is retried with it."),
        )?;
        while let Some(cur) = frontier.pop() {
            let deps: Vec<String> = {
                let mut st = c.prepare("SELECT id, depends_on FROM jobs WHERE state = 'queued'")?;
                let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                rows.filter_map(|x| x.ok())
                    .filter(|(_, d)| {
                        serde_json::from_str::<Vec<String>>(d).unwrap_or_default().contains(&cur)
                    })
                    .map(|(i, _)| i)
                    .collect()
            };
            for d in deps {
                c.execute(
                    "UPDATE jobs SET state = 'cancelled', error = ?2, finished_at = ?3, updated_at = ?3 WHERE id = ?1 AND state = 'queued'",
                    params![d, err, now()],
                )?;
                frontier.push(d);
            }
        }
        Ok(())
    }
}

impl JobStore for LocalJobStore {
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
        let mut c = self.conn();
        let tx = c.transaction()?;
        let chain = ChainRecord {
            id: ChainId::new(),
            owner: owner.into(),
            project: project.into(),
            name: name.into(),
            max_parallel: max_parallel.max(1),
            created_at: now(),
        };
        tx.execute(
            "INSERT INTO chains (id, owner, project, name, max_parallel, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![chain.id.0, owner, project, name, chain.max_parallel, chain.created_at],
        )?;
        let ids: Vec<JobId> = jobs.iter().map(|_| JobId::new()).collect();
        for (i, j) in jobs.iter().enumerate() {
            if j.depends_on.iter().any(|&d| d >= i) {
                bail!("step {i} may only depend on earlier steps");
            }
            let deps: Vec<&JobId> = j.depends_on.iter().map(|&d| &ids[d]).collect();
            let ts = now();
            tx.execute(
                "INSERT INTO jobs (id, owner, project, chain, step, depends_on, class, state, spec, progress, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'queued', ?8, ?9, ?10, ?10)",
                params![
                    ids[i].0,
                    owner,
                    project,
                    chain.id.0,
                    i as i64,
                    serde_json::to_string(&deps)?,
                    j.class.as_str(),
                    serde_json::to_string(&j.spec)?,
                    serde_json::to_string(&Progress { done: 0, total: None, stage: "queued".into() })?,
                    ts
                ],
            )?;
        }
        tx.commit()?;
        let recs = ids
            .iter()
            .map(|id| Self::load(&c, &id.0).map(|r| r.expect("just inserted")))
            .collect::<Result<_>>()?;
        Ok((chain, recs))
    }

    fn get(&self, owner: &str, id: &JobId) -> Result<JobRecord> {
        match Self::load(&self.conn(), &id.0)? {
            Some(j) if j.owner == owner => Ok(j),
            _ => Err(NotFound(format!("job {id}")).into()),
        }
    }

    fn get_any(&self, id: &JobId) -> Result<Option<JobRecord>> {
        Self::load(&self.conn(), &id.0)
    }

    fn list(&self, owner: &str, project: &str, limit: i64) -> Result<Vec<JobRecord>> {
        let c = self.conn();
        let mut st = c.prepare(&format!("SELECT {COLS} FROM jobs WHERE owner = ?1 AND project = ?2 ORDER BY created_at DESC, step DESC LIMIT ?3"))?;
        let rows = st.query_map(params![owner, project, limit.clamp(1, 1000)], row_job)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn chain_jobs(&self, owner: &str, chain: &ChainId) -> Result<Vec<JobRecord>> {
        let c = self.conn();
        let mut st =
            c.prepare(&format!("SELECT {COLS} FROM jobs WHERE owner = ?1 AND chain = ?2 ORDER BY step"))?;
        let rows = st.query_map(params![owner, chain.0], row_job)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn claim(&self, worker: &str, class: JobClass, lease_secs: u64) -> Result<Option<(JobRecord, String)>> {
        let mut c = self.conn();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let candidates: Vec<(String, String, Option<String>)> = {
            let mut st = tx.prepare("SELECT id, depends_on, chain FROM jobs WHERE state = 'queued' AND class = ?1 ORDER BY created_at, step LIMIT 200")?;
            let rows = st.query_map([class.as_str()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut chosen = None;
        for (id, deps, chain) in candidates {
            let deps: Vec<String> = serde_json::from_str(&deps).unwrap_or_default();
            let ready = deps.iter().all(|d| {
                tx.query_row("SELECT state FROM jobs WHERE id = ?1", [d], |r| r.get::<_, String>(0))
                    .optional()
                    .ok()
                    .flatten()
                    .as_deref()
                    == Some("succeeded")
            });
            if !ready {
                continue;
            }
            if let Some(ch) = &chain {
                let running: i64 = tx.query_row(
                    "SELECT count(*) FROM jobs WHERE chain = ?1 AND state IN ('running','cancel_requested')",
                    [ch],
                    |r| r.get(0),
                )?;
                let max: i64 = tx
                    .query_row("SELECT max_parallel FROM chains WHERE id = ?1", [ch], |r| r.get(0))
                    .optional()?
                    .unwrap_or(1);
                if running >= max {
                    continue;
                }
            }
            chosen = Some(id);
            break;
        }
        let Some(id) = chosen else { return Ok(None) };
        let token = ulid::Ulid::generate().to_string();
        let ts = now();
        tx.execute(
            "UPDATE jobs SET state = 'running', lease_token = ?2, lease_expires = ?3, worker = ?4, attempts = attempts + 1,
             started_at = COALESCE(started_at, ?5), updated_at = ?5, error = NULL WHERE id = ?1 AND state = 'queued'",
            params![id, token, ms() + lease_secs as i64 * 1000, worker, ts],
        )?;
        tx.commit()?;
        Ok(Self::load(&c, &id)?.map(|j| (j, token)))
    }

    fn heartbeat(&self, id: &JobId, token: &str, lease_secs: u64) -> Result<bool> {
        let n = self.conn().execute(
            "UPDATE jobs SET lease_expires = ?3, updated_at = ?4 WHERE id = ?1 AND lease_token = ?2 AND state IN ('running','cancel_requested')",
            params![id.0, token, ms() + lease_secs as i64 * 1000, now()],
        )?;
        Ok(n == 1)
    }

    fn progress(&self, id: &JobId, token: &str, p: &Progress) -> Result<bool> {
        let n = self.conn().execute(
            "UPDATE jobs SET progress = ?3, updated_at = ?4 WHERE id = ?1 AND lease_token = ?2 AND state IN ('running','cancel_requested')",
            params![id.0, token, serde_json::to_string(p)?, now()],
        )?;
        Ok(n == 1)
    }

    fn finish(&self, id: &JobId, token: &str, outcome: Outcome) -> Result<bool> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let (state, error, result) = match &outcome {
            Outcome::Succeeded(r) => ("succeeded", None, Some(serde_json::to_string(r)?)),
            Outcome::Failed(e) => ("failed", Some(serde_json::to_string(e)?), None),
            Outcome::Cancelled(e) => (
                "cancelled",
                Some(serde_json::to_string(&e.clone().unwrap_or_else(JobError::cancelled))?),
                None,
            ),
        };
        let ts = now();
        let n = tx.execute(
            "UPDATE jobs SET state = ?3, error = ?4, result = ?5, lease_token = NULL, lease_expires = NULL, finished_at = ?6, updated_at = ?6
             WHERE id = ?1 AND lease_token = ?2 AND state IN ('running','cancel_requested')",
            params![id.0, token, state, error, result, ts],
        )?;
        if n == 1 && state != "succeeded" {
            Self::cancel_dependents(&tx, &id.0)?;
        }
        tx.commit()?;
        Ok(n == 1)
    }

    fn request_cancel(&self, owner: &str, id: &JobId) -> Result<JobRecord> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let j = Self::load(&tx, &id.0)?
            .filter(|j| j.owner == owner)
            .ok_or_else(|| NotFound(format!("job {id}")))?;
        let ts = now();
        match j.state {
            JobState::Queued => {
                tx.execute(
                    "UPDATE jobs SET state = 'cancelled', error = ?2, finished_at = ?3, updated_at = ?3 WHERE id = ?1",
                    params![id.0, serde_json::to_string(&JobError::cancelled())?, ts],
                )?;
                Self::cancel_dependents(&tx, &id.0)?;
            }
            JobState::Running => {
                tx.execute(
                    "UPDATE jobs SET state = 'cancel_requested', updated_at = ?2 WHERE id = ?1",
                    params![id.0, ts],
                )?;
            }
            _ => {}
        }
        tx.commit()?;
        Self::load(&c, &id.0)?.ok_or_else(|| anyhow!("job vanished"))
    }

    fn retry(&self, owner: &str, id: &JobId) -> Result<JobRecord> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let j = Self::load(&tx, &id.0)?
            .filter(|j| j.owner == owner)
            .ok_or_else(|| NotFound(format!("job {id}")))?;
        if !matches!(j.state, JobState::Failed | JobState::Cancelled) {
            bail!("only failed or cancelled jobs can be retried (this one is {})", j.state.as_str());
        }
        // Re-queue the job and every dependent that was cancelled because of it.
        let mut todo = vec![id.0.clone()];
        let mut seen = BTreeSet::new();
        let ts = now();
        while let Some(cur) = todo.pop() {
            if !seen.insert(cur.clone()) {
                continue;
            }
            tx.execute(
                "UPDATE jobs SET state = 'queued', error = NULL, result = NULL, generation = generation + 1, attempts = 0,
                 progress = ?2, finished_at = NULL, updated_at = ?3 WHERE id = ?1",
                params![cur, serde_json::to_string(&Progress { done: 0, total: None, stage: "queued".into() })?, ts],
            )?;
            let mut st = tx.prepare("SELECT id, depends_on, error FROM jobs WHERE state = 'cancelled'")?;
            let rows = st.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
            })?;
            for (dep_id, deps, err) in rows.flatten() {
                let by_dep = err.as_deref().is_some_and(|e| e.contains("dependency_failed"));
                if by_dep && serde_json::from_str::<Vec<String>>(&deps).unwrap_or_default().contains(&cur) {
                    todo.push(dep_id);
                }
            }
        }
        tx.commit()?;
        Self::load(&c, &id.0)?.ok_or_else(|| anyhow!("job vanished"))
    }

    fn reap_expired(&self, max_attempts: i64) -> Result<u64> {
        let c = self.conn();
        let ts = now();
        let lost = serde_json::to_string(
            &JobError::new("interrupted", "the worker stopped responding")
                .retryable()
                .action("Retry the job."),
        )?;
        let a = c.execute(
            "UPDATE jobs SET state = 'cancelled', lease_token = NULL, finished_at = ?2, updated_at = ?2, error = ?3
             WHERE state = 'cancel_requested' AND lease_expires < ?1",
            params![ms(), ts, serde_json::to_string(&JobError::cancelled())?],
        )?;
        let b = c.execute(
            "UPDATE jobs SET state = CASE WHEN attempts >= ?2 THEN 'failed' ELSE 'queued' END,
             error = CASE WHEN attempts >= ?2 THEN ?4 ELSE NULL END,
             finished_at = CASE WHEN attempts >= ?2 THEN ?3 ELSE NULL END,
             lease_token = NULL, updated_at = ?3 WHERE state = 'running' AND lease_expires < ?1",
            params![ms(), max_attempts, ts, lost],
        )?;
        Ok((a + b) as u64)
    }

    fn rehydrate(&self) -> Result<u64> {
        let c = self.conn();
        let ts = now();
        let e = serde_json::to_string(
            &JobError::new("interrupted", "the app closed while this job was running")
                .retryable()
                .action("Retry the job to run it again."),
        )?;
        let n = c.execute(
            "UPDATE jobs SET state = 'failed', error = ?1, lease_token = NULL, finished_at = ?2, updated_at = ?2 WHERE state IN ('running','cancel_requested')",
            params![e, ts],
        )?;
        let ids: Vec<String> = {
            let mut st = c.prepare("SELECT id FROM jobs WHERE state = 'failed' AND finished_at = ?1")?;
            st.query_map([&ts], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for id in ids {
            Self::cancel_dependents(&c, &id)?;
        }
        Ok(n as u64)
    }

    fn save_recipe(
        &self,
        owner: &str,
        project: &str,
        name: &str,
        def: &RecipeDefinition,
    ) -> Result<RecipeRecord> {
        let r = RecipeRecord {
            id: RecipeId::new(),
            owner: owner.into(),
            project: project.into(),
            name: name.into(),
            definition: def.clone(),
            created_at: now(),
        };
        self.conn().execute(
            "INSERT INTO recipes (id, owner, project, name, definition, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![r.id.0, owner, project, name, serde_json::to_string(def)?, r.created_at],
        )?;
        Ok(r)
    }

    fn recipes(&self, owner: &str, project: &str) -> Result<Vec<RecipeRecord>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT id, owner, project, name, definition, created_at FROM recipes WHERE owner = ?1 AND project = ?2 ORDER BY created_at DESC")?;
        let rows = st.query_map(params![owner, project], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        rows.map(|x| {
            let (id, owner, project, name, def, created_at) = x?;
            Ok(RecipeRecord {
                id: RecipeId(id),
                owner,
                project,
                name,
                definition: serde_json::from_str(&def)?,
                created_at,
            })
        })
        .collect()
    }

    fn recipe(&self, owner: &str, id: &RecipeId) -> Result<RecipeRecord> {
        let c = self.conn();
        let row = c
            .query_row(
                "SELECT project, name, definition, created_at FROM recipes WHERE id = ?1 AND owner = ?2",
                params![id.0, owner],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| NotFound(format!("recipe {id}")))?;
        Ok(RecipeRecord {
            id: id.clone(),
            owner: owner.into(),
            project: row.0,
            name: row.1,
            definition: serde_json::from_str(&row.2)?,
            created_at: row.3,
        })
    }

    fn delete_recipe(&self, owner: &str, id: &RecipeId) -> Result<()> {
        let n =
            self.conn().execute("DELETE FROM recipes WHERE id = ?1 AND owner = ?2", params![id.0, owner])?;
        if n == 0 {
            return Err(NotFound(format!("recipe {id}")).into());
        }
        Ok(())
    }
}
