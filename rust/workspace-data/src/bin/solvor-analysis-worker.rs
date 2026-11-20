//! Stand-alone analysis worker (`solvor-analysis-worker --analysis-worker <job dir>`), used by the
//! runner tests and for running a staged job by hand. The desktop app and the hosted API act as
//! their own workers with the same flag.
//!
//! `SOLVOR_WORKER_TEST_HANG=1` simulates a native call that never reaches a cancellation check
//! (for the runner's kill-after-grace test).

fn main() {
    if std::env::var_os("SOLVOR_WORKER_TEST_HANG").is_some() {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    match solvor_workspace_data::jobs::worker::maybe_worker() {
        Some(code) => std::process::exit(code),
        None => {
            eprintln!("usage: solvor-analysis-worker --analysis-worker <job dir>");
            std::process::exit(64);
        }
    }
}
