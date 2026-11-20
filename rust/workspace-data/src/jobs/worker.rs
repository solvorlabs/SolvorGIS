//! Worker side of a job: runs one analysis from a staged job directory.
//!
//! Protocol (the job directory is `staging/<job>/<generation>`):
//! * `job.json`: the [`WorkerJob`] (resolved inputs, output directory, scratch budget);
//! * progress: one JSON line per update on stdout (`{"done":…,"total":…,"stage":…}`);
//! * cancellation: the supervisor creates `cancel`; the worker stops at its next safe boundary;
//! * result: `status.json` with `{"ok": RunOutput}` or `{"error": JobError}`. Exit code 0 on
//!   success, 3 when cancelled, 2 on a typed error.
//!
//! The same function backs the isolated process (`<host exe> --analysis-worker <dir>`) and the
//! in-process mode used by tests.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::analysis::{self, Ctx, JobError, Progress, RunOutput, WorkerJob};

pub const JOB_FILE: &str = "job.json";
pub const STATUS_FILE: &str = "status.json";
pub const CANCEL_FILE: &str = "cancel";
/// Command-line flag a host executable recognises to act as a worker.
pub const WORKER_FLAG: &str = "--analysis-worker";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<RunOutput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JobError>,
}

/// Run the job in `dir`, reporting progress through `report`, stopping when `cancel` is set.
pub fn run_dir(dir: &Path, cancel: Arc<AtomicBool>, report: Box<dyn FnMut(&Progress) + Send>) -> Status {
    let job: WorkerJob = match std::fs::read(dir.join(JOB_FILE))
        .map_err(anyhow::Error::from)
        .and_then(|b| Ok(serde_json::from_slice(&b)?))
    {
        Ok(j) => j,
        Err(e) => {
            return Status {
                ok: None,
                error: Some(JobError::new("internal", format!("job file unreadable: {e:#}"))),
            };
        }
    };
    let mut ctx = Ctx::new(cancel, dir.to_path_buf(), job.scratch_budget, report);
    // Native code may panic on unexpected input; report it as a job error instead of a crash.
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| analysis::run(&job, &mut ctx)));
    let status = match res {
        Ok(Ok(out)) => Status { ok: Some(out), error: None },
        Ok(Err(e)) => Status { ok: None, error: Some(e) },
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            Status {
                ok: None,
                error: Some(
                    JobError::new("internal", format!("the analysis stopped unexpectedly: {msg}"))
                        .retryable(),
                ),
            }
        }
    };
    let _ = std::fs::write(dir.join(STATUS_FILE), serde_json::to_vec_pretty(&status).unwrap_or_default());
    status
}

/// Entry point of the isolated worker process. Returns the process exit code.
pub fn worker_main(dir: &Path) -> i32 {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        // Watch for the cancel marker (the supervisor cannot signal portably).
        let (cancel, marker) = (cancel.clone(), dir.join(CANCEL_FILE));
        std::thread::spawn(move || {
            loop {
                if marker.exists() {
                    cancel.store(true, Ordering::Relaxed);
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }
    let last = Mutex::new(Instant::now() - Duration::from_secs(1));
    let report = Box::new(move |p: &Progress| {
        let mut l = last.lock().unwrap_or_else(|e| e.into_inner());
        if l.elapsed() >= Duration::from_millis(200) || p.done == 0 {
            *l = Instant::now();
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{}", serde_json::to_string(p).unwrap_or_default());
            let _ = out.flush();
        }
    });
    let status = run_dir(dir, cancel, report);
    match status.error {
        None => 0,
        Some(e) if e.code == "cancelled" => 3,
        Some(_) => 2,
    }
}

/// If the process arguments are `--analysis-worker <dir>`, run as a worker and return the exit
/// code; otherwise None. Hosts call this first thing in `main`.
pub fn maybe_worker() -> Option<i32> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(WORKER_FLAG) {
        return None;
    }
    let dir = PathBuf::from(args.next()?);
    Some(worker_main(&dir))
}
