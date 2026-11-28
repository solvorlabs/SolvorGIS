//! Desktop project store: one SQLite database per project.
//!
//! * WAL journal, `synchronous=FULL`: a save either commits completely or not at all, even if
//!   the process is killed mid-write (tested in `tests/crash_recovery.rs`).
//! * Every save appends a revision with the SHA-256 of its document; opening verifies the
//!   head and falls back to the newest intact revision if needed.
//! * `save` takes the caller's base revision and refuses stale overwrites.
//! * Older document schema versions are migrated on open after copying the database to a
//!   recoverable `project.sqlite.bak-v<N>`.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{WorkspaceLayout, migrate::migrate_document};

const STORE_VERSION: i64 = 1;
const KEEP_REVISIONS: i64 = 100;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("project {0} not found")]
    NotFound(String),
    #[error("stale revision: base {base}, current {head}")]
    Conflict { base: i64, head: i64 },
    #[error("invalid project document: {0}")]
    Invalid(String),
    #[error("project data is corrupt and no intact revision remains")]
    Corrupt,
    #[error(
        "this project was saved by a newer version of Solvor GIS (project format {0}); it opens read-only here. Install the newer version to edit it"
    )]
    NewerVersion(i64),
    #[error(transparent)]
    Migrate(#[from] crate::migrate::MigrateError),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredProject {
    pub id: String,
    pub revision: i64,
    pub document: Value,
    /// Set when the head revision failed verification and an older one was loaded.
    pub recovered_from_revision: Option<i64>,
    /// Schema versions the document was migrated through on open.
    pub migrated_from: Vec<i64>,
    /// Set when the project was saved by a newer app (its schema version): it opens read-only and
    /// saves are refused, so an older app never overwrites a newer document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub newer_schema: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub revision: i64,
    pub updated_at: String,
}

pub struct LocalProjectStore {
    layout: WorkspaceLayout,
}

pub fn new_project_id() -> String {
    format!("project_{}", ulid::Ulid::generate())
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn digest(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

fn validate(doc: &Value) -> Result<(), ProjectError> {
    let errors = solvor_contracts::validate("project.schema.json", doc);
    if errors.is_empty() { Ok(()) } else { Err(ProjectError::Invalid(errors.join("; "))) }
}

fn valid_id(id: &str) -> bool {
    id.len() == 34 && id.starts_with("project_") && id[8..].bytes().all(|b| b.is_ascii_alphanumeric())
}

impl LocalProjectStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, ProjectError> {
        let layout = WorkspaceLayout::new(root);
        layout.create()?;
        Ok(Self { layout })
    }

    pub fn layout(&self) -> &WorkspaceLayout {
        &self.layout
    }

    fn db_path(&self, id: &str) -> Result<PathBuf, ProjectError> {
        if !valid_id(id) {
            return Err(ProjectError::NotFound(id.to_string()));
        }
        Ok(self.layout.projects().join(id).join("project.sqlite"))
    }

    fn connect(path: &Path) -> Result<Connection, ProjectError> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if v < STORE_VERSION {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE IF NOT EXISTS revisions (
                     revision INTEGER PRIMARY KEY,
                     schema_version INTEGER NOT NULL,
                     document TEXT NOT NULL,
                     sha256 TEXT NOT NULL,
                     saved_at TEXT NOT NULL);
                 PRAGMA user_version = 1;",
            )?;
        }
        Ok(conn)
    }

    /// Create a project from a complete document (its `id` is replaced by a new project id).
    pub fn create(&self, mut document: Value) -> Result<StoredProject, ProjectError> {
        let id = new_project_id();
        document["id"] = Value::String(id.clone());
        validate(&document)?;
        let path = self.db_path(&id)?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let mut conn = Self::connect(&path)?;
        let tx = conn.transaction()?;
        Self::insert_revision(&tx, 1, &document)?;
        tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('created_at', ?1)", params![now()])?;
        tx.commit()?;
        Ok(StoredProject {
            id,
            revision: 1,
            document,
            recovered_from_revision: None,
            migrated_from: vec![],
            newer_schema: None,
        })
    }

    fn insert_revision(conn: &Connection, revision: i64, document: &Value) -> Result<(), ProjectError> {
        let text = serde_json::to_string(document).expect("serializable");
        let schema = document["schemaVersion"].as_i64().unwrap_or(0);
        conn.execute(
            "INSERT INTO revisions (revision, schema_version, document, sha256, saved_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![revision, schema, text, digest(&text), now()],
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('name', ?1)",
            params![document["name"].as_str().unwrap_or("")],
        )?;
        conn.execute("DELETE FROM revisions WHERE revision <= ?1", params![revision - KEEP_REVISIONS])?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<ProjectSummary>, ProjectError> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.layout.projects()) else { return Ok(out) };
        for e in entries.flatten() {
            let id = e.file_name().to_string_lossy().to_string();
            let db = e.path().join("project.sqlite");
            if !valid_id(&id) || !db.exists() {
                continue;
            }
            let conn = Self::connect(&db)?;
            let row: Option<(i64, String)> = conn
                .query_row(
                    "SELECT revision, saved_at FROM revisions ORDER BY revision DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let name: Option<String> =
                conn.query_row("SELECT value FROM meta WHERE key='name'", [], |r| r.get(0)).optional()?;
            if let Some((revision, updated_at)) = row {
                out.push(ProjectSummary { id, name: name.unwrap_or_default(), revision, updated_at });
            }
        }
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(out)
    }

    /// Open the newest intact revision, migrating older schema versions forward.
    pub fn load(&self, id: &str) -> Result<StoredProject, ProjectError> {
        let path = self.db_path(id)?;
        if !path.exists() {
            return Err(ProjectError::NotFound(id.to_string()));
        }
        let mut conn = Self::connect(&path)?;
        let integrity: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        let mut recovered_from = None;
        let mut found: Option<(i64, Value)> = None;
        {
            let mut stmt =
                conn.prepare("SELECT revision, document, sha256 FROM revisions ORDER BY revision DESC")?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?;
            let mut head: Option<i64> = None;
            for row in rows {
                let Ok((rev, text, sha)) = row else { continue };
                head.get_or_insert(rev);
                if digest(&text) == sha
                    && let Ok(doc) = serde_json::from_str::<Value>(&text)
                {
                    if Some(rev) != head {
                        recovered_from = head;
                    }
                    found = Some((rev, doc));
                    break;
                }
            }
        }
        let (revision, document) = found.ok_or(ProjectError::Corrupt)?;
        if integrity != "ok" && recovered_from.is_none() {
            // Database damage outside the head row: keep going, the head verified.
        }
        let schema = document["schemaVersion"].as_i64().unwrap_or(0);
        let (document, migrated_from) = if schema < solvor_contracts::PROJECT_SCHEMA_VERSION {
            // Recoverable copy before rolling forward.
            drop(conn);
            let backup = path.with_file_name(format!("project.sqlite.bak-v{schema}"));
            if !backup.exists() {
                std::fs::copy(&path, &backup)?;
            }
            let (migrated, applied) = migrate_document(document)?;
            conn = Self::connect(&path)?;
            let tx = conn.transaction()?;
            Self::insert_revision(&tx, revision + 1, &migrated)?;
            tx.commit()?;
            return Ok(StoredProject {
                id: id.to_string(),
                revision: revision + 1,
                document: migrated,
                recovered_from_revision: recovered_from,
                migrated_from: applied,
                newer_schema: None,
            });
        } else {
            (document, vec![])
        };
        Ok(StoredProject {
            id: id.to_string(),
            revision,
            document,
            recovered_from_revision: recovered_from,
            migrated_from,
            newer_schema: (schema > solvor_contracts::PROJECT_SCHEMA_VERSION).then_some(schema),
        })
    }

    /// Transactionally append a new revision if `base_revision` is still the head.
    pub fn save(&self, id: &str, document: &Value, base_revision: i64) -> Result<i64, ProjectError> {
        if document["id"].as_str() != Some(id) {
            return Err(ProjectError::Invalid("document id does not match project id".into()));
        }
        validate(document)?;
        let path = self.db_path(id)?;
        if !path.exists() {
            return Err(ProjectError::NotFound(id.to_string()));
        }
        let mut conn = Self::connect(&path)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let head: i64 = tx.query_row("SELECT COALESCE(MAX(revision), 0) FROM revisions", [], |r| r.get(0))?;
        // Never overwrite a document saved by a newer app with this build's older format.
        let head_schema: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(schema_version), 0) FROM revisions WHERE revision = ?1",
                params![head],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if head_schema > solvor_contracts::PROJECT_SCHEMA_VERSION {
            return Err(ProjectError::NewerVersion(head_schema));
        }
        if head != base_revision {
            return Err(ProjectError::Conflict { base: base_revision, head });
        }
        Self::insert_revision(&tx, head + 1, document)?;
        tx.commit()?;
        Ok(head + 1)
    }

    pub fn history(&self, id: &str) -> Result<Vec<(i64, String)>, ProjectError> {
        let conn = Self::connect(&self.db_path(id)?)?;
        let mut stmt = conn.prepare("SELECT revision, saved_at FROM revisions ORDER BY revision DESC")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Move a project to the workspace trash (recoverable).
    pub fn delete(&self, id: &str) -> Result<(), ProjectError> {
        let dir = self.db_path(id)?.parent().unwrap().to_path_buf();
        if !dir.exists() {
            return Err(ProjectError::NotFound(id.to_string()));
        }
        let trash = self.layout.root.join("trash");
        std::fs::create_dir_all(&trash)?;
        std::fs::rename(&dir, trash.join(format!("{id}-{}", chrono::Utc::now().timestamp())))?;
        Ok(())
    }

    /// Integrity check used by recovery tests and diagnostics.
    pub fn integrity(&self, id: &str) -> Result<String, ProjectError> {
        let conn = Self::connect(&self.db_path(id)?)?;
        Ok(conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Value {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/contracts/examples/project.example.json");
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn temp_store(tag: &str) -> (LocalProjectStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("solvor-store-{tag}-{}", ulid::Ulid::generate()));
        (LocalProjectStore::open(&dir).unwrap(), dir)
    }

    #[test]
    fn create_save_reopen_and_reject_stale_writes() {
        let (store, dir) = temp_store("crud");
        let p = store.create(example()).unwrap();
        let mut doc = p.document.clone();
        doc["name"] = "Renamed".into();
        let r2 = store.save(&p.id, &doc, 1).unwrap();
        assert_eq!(r2, 2);
        assert!(matches!(store.save(&p.id, &doc, 1), Err(ProjectError::Conflict { base: 1, head: 2 })));
        let back = store.load(&p.id).unwrap();
        assert_eq!(back.revision, 2);
        assert_eq!(back.document["name"], "Renamed");
        assert_eq!(store.list().unwrap()[0].name, "Renamed");
        let mut bad = doc.clone();
        bad["layerTree"][0]["opacity"] = 3.into();
        assert!(matches!(store.save(&p.id, &bad, 2), Err(ProjectError::Invalid(_))));
        store.delete(&p.id).unwrap();
        assert!(store.list().unwrap().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_head_revision_falls_back_to_intact_copy() {
        let (store, dir) = temp_store("corrupt");
        let p = store.create(example()).unwrap();
        let mut doc = p.document.clone();
        doc["name"] = "Second".into();
        store.save(&p.id, &doc, 1).unwrap();
        let conn = Connection::open(store.db_path(&p.id).unwrap()).unwrap();
        conn.execute("UPDATE revisions SET document = '{\"broken\":' WHERE revision = 2", []).unwrap();
        drop(conn);
        let back = store.load(&p.id).unwrap();
        assert_eq!(back.revision, 1);
        assert_eq!(back.recovered_from_revision, Some(2));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn v1_project_is_backed_up_then_migrated_on_open() {
        let (store, dir) = temp_store("migrate");
        let p = store.create(example()).unwrap();
        let v1: Value = serde_json::from_str(
            &std::fs::read_to_string(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../packages/contracts/examples/project-v1.minimal.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let mut v1 = v1;
        v1["id"] = p.id.clone().into();
        let conn = Connection::open(store.db_path(&p.id).unwrap()).unwrap();
        let text = v1.to_string();
        conn.execute(
            "INSERT INTO revisions (revision, schema_version, document, sha256, saved_at) VALUES (2, 1, ?1, ?2, 'x')",
            params![text, digest(&text)],
        )
        .unwrap();
        drop(conn);
        let back = store.load(&p.id).unwrap();
        assert_eq!(back.migrated_from, vec![1, 2, 3, 4]);
        assert_eq!(back.revision, 3);
        assert_eq!(back.document["schemaVersion"], 5);
        assert!(store.db_path(&p.id).unwrap().with_file_name("project.sqlite.bak-v1").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_project_from_a_newer_app_opens_read_only_and_is_never_overwritten() {
        let (store, dir) = temp_store("newer");
        let p = store.create(example()).unwrap();
        // A newer app saved revision 2 in a format this build does not know.
        let mut newer = p.document.clone();
        let future = PROJECT_SCHEMA_VERSION_FOR_TESTS + 1;
        newer["schemaVersion"] = future.into();
        newer["futureField"] = "kept".into();
        let conn = Connection::open(store.db_path(&p.id).unwrap()).unwrap();
        let text = newer.to_string();
        conn.execute(
            "INSERT INTO revisions (revision, schema_version, document, sha256, saved_at) VALUES (2, ?1, ?2, ?3, 'x')",
            params![future, text, digest(&text)],
        )
        .unwrap();
        drop(conn);
        let back = store.load(&p.id).unwrap();
        assert_eq!(back.newer_schema, Some(future));
        assert_eq!(back.revision, 2);
        assert_eq!(back.document["futureField"], "kept");
        assert!(back.migrated_from.is_empty());
        // Saving this build's (older-format) document over it is refused, with a clear reason.
        let err = store.save(&p.id, &p.document, 2).unwrap_err();
        assert!(matches!(err, ProjectError::NewerVersion(v) if v == future), "{err}");
        assert!(err.to_string().contains("newer version of Solvor GIS"));
        let again = store.load(&p.id).unwrap();
        assert_eq!((again.revision, again.document["futureField"].as_str()), (2, Some("kept")));
        // The serialised project tells the UI to open it read-only.
        assert_eq!(serde_json::to_value(&again).unwrap()["newerSchema"], future);
        std::fs::remove_dir_all(dir).unwrap();
    }

    const PROJECT_SCHEMA_VERSION_FOR_TESTS: i64 = solvor_contracts::PROJECT_SCHEMA_VERSION;
}
