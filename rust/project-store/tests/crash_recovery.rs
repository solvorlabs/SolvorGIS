//! Kill the writer process mid-save, repeatedly, and verify the project always reopens
//! intact at (or after) the last revision the writer reported as committed.

use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use solvor_project_store::local::LocalProjectStore;

fn big_document(id: &str, rev: i64) -> Value {
    let layers: Vec<Value> = (0..400)
        .map(|i| {
            json!({"kind": "layer", "id": format!("l{i}"), "name": format!("Layer {i} rev {rev} {}", "x".repeat(150)),
                   "source": {"datasetLogicalId": "osm.buildings"}, "visible": i % 2 == 0, "opacity": 0.5})
        })
        .collect();
    json!({"id": id, "schemaVersion": solvor_contracts::PROJECT_SCHEMA_VERSION, "name": format!("rev {rev}"), "createdAt": "2026-11-19T12:00:00Z",
           "basemap": "street", "views": [{"id": "main", "center": [4.36, 52.01], "zoom": 14}],
           "layerTree": layers, "bookmarks": []})
}

/// Child mode: saves continuously, printing each committed revision.
#[test]
fn crash_child_writer() {
    let Ok(root) = std::env::var("SOLVOR_CRASH_ROOT") else { return };
    let id = std::env::var("SOLVOR_CRASH_ID").unwrap();
    let store = LocalProjectStore::open(PathBuf::from(root)).unwrap();
    let mut rev = store.load(&id).unwrap().revision;
    loop {
        let next = store.save(&id, &big_document(&id, rev + 1), rev).unwrap();
        println!("committed {next}");
        rev = next;
    }
}

#[test]
fn killing_the_app_mid_save_never_corrupts_the_project() {
    let root = std::env::temp_dir().join(format!("solvor-crash-{}", std::process::id()));
    let store = LocalProjectStore::open(&root).unwrap();
    let p = store.create(big_document("project_00000000000000000000000000", 0)).unwrap();
    let exe = std::env::current_exe().unwrap();
    let mut kills = 0;
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    for round in 0..25 {
        let mut child = Command::new(&exe)
            .args(["--exact", "crash_child_writer", "--nocapture", "--test-threads=1"])
            .env("SOLVOR_CRASH_ROOT", &root)
            .env("SOLVOR_CRASH_ID", &p.id)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(r) = line.strip_prefix("committed ") {
                    let _ = tx.send(r.parse::<i64>().unwrap());
                }
            }
        });
        // pseudo-random kill point between 30 and 250 ms after the first commit
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let delay = Duration::from_millis(30 + seed % 220);
        let mut last = rx.recv_timeout(Duration::from_secs(30)).expect("writer never committed");
        let t0 = Instant::now();
        while t0.elapsed() < delay {
            if let Ok(r) = rx.try_recv() {
                last = r;
            }
        }
        child.kill().unwrap(); // TerminateProcess on Windows, SIGKILL on Unix
        child.wait().unwrap();
        while let Ok(r) = rx.try_recv() {
            last = r;
        }
        kills += 1;
        let back = store.load(&p.id).unwrap_or_else(|e| panic!("round {round}: reopen failed: {e}"));
        assert_eq!(store.integrity(&p.id).unwrap(), "ok", "round {round}");
        assert!(
            back.revision >= last,
            "round {round}: lost committed revision {last} (head {})",
            back.revision
        );
        assert!(back.recovered_from_revision.is_none(), "round {round}: head revision was torn");
        assert_eq!(back.document["name"], format!("rev {}", back.revision));
        assert!(solvor_contracts::validate("project.schema.json", &back.document).is_empty());
    }
    assert_eq!(kills, 25);
    let _ = std::fs::remove_dir_all(root);
}
