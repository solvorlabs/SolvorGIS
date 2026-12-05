//! Feature stores: one interface over the desktop GeoPackage and the hosted PostGIS database.
//!
//! A store keeps user datasets (one table each), the dataset registry and the edit history.
//! [`FeatureStore::apply`] changes data, the registry revision and the history in one
//! transaction. SQL is only used for attribute filters, keyset pagination and a bounding-box
//! prefilter; exact spatial predicates run in Rust (see `query.rs`).

pub mod gpkg;
#[cfg(feature = "postgres")]
pub mod pg;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    expr::Dialect,
    model::{DatasetRecord, Feature, FieldDef, FieldType, LineageStep, NewFeature, qi, table_name},
};

/// Keyset cursor: the sort value and fid of the last row of the previous page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cursor {
    pub value: Value,
    pub fid: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageRequest {
    /// Compiled SQL filter (from `expr::to_sql`), never user text.
    #[serde(skip)]
    pub filter_sql: Option<String>,
    pub sort: Option<String>,
    #[serde(default)]
    pub desc: bool,
    pub after: Option<Cursor>,
    pub limit: usize,
    /// Envelope prefilter in the dataset CRS [minx, miny, maxx, maxy].
    pub bbox: Option<[f64; 4]>,
    /// Restrict to these fids.
    pub fids: Option<Vec<i64>>,
    #[serde(default)]
    pub with_total: bool,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub rows: Vec<Feature>,
    pub next: Option<Cursor>,
    pub total: Option<i64>,
}

/// A feature in a patch (geometry as hex WKB so the history is plain JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchFeature {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wkb: Option<String>,
    #[serde(default)]
    pub props: Map<String, Value>,
}

impl PatchFeature {
    pub fn from_feature(f: &Feature) -> Self {
        Self { wkb: f.wkb.as_ref().map(hex::encode), props: f.props.clone() }
    }
    pub fn wkb_bytes(&self) -> Result<Option<Vec<u8>>> {
        Ok(match &self.wkb {
            Some(h) => Some(hex::decode(h)?),
            None => None,
        })
    }
}

/// One feature-level change. `before: None` = insert, `after: None` = delete.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub fid: i64,
    pub before: Option<PatchFeature>,
    pub after: Option<PatchFeature>,
}

/// A reversible change set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Patch {
    #[serde(default)]
    pub add_fields: Vec<FieldDef>,
    #[serde(default)]
    pub drop_fields: Vec<FieldDef>,
    #[serde(default)]
    pub changes: Vec<Change>,
}

impl Patch {
    pub fn inverse(&self) -> Patch {
        Patch {
            add_fields: self.drop_fields.clone(),
            drop_fields: self.add_fields.clone(),
            changes: self
                .changes
                .iter()
                .rev()
                .map(|c| Change { fid: c.fid, before: c.after.clone(), after: c.before.clone() })
                .collect(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.add_fields.is_empty() && self.drop_fields.is_empty() && self.changes.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub seq: i64,
    pub dataset: String,
    /// Dataset revision produced by this entry.
    pub revision: i64,
    pub label: String,
    /// done | undone
    pub state: String,
    pub created_at: String,
    #[serde(skip)]
    pub patch: Patch,
    /// Number of features the entry touched.
    pub features: usize,
}

/// How an applied patch is recorded.
#[derive(Debug, Clone)]
pub enum HistoryMode {
    /// A new edit: pushed onto the undo stack; the redo stack is cleared.
    Push(String),
    /// Undo of entry `seq` (the patch passed in is its inverse).
    Undo(i64),
    /// Redo of entry `seq`.
    Redo(i64),
    /// Not recorded (import, refresh, internal).
    None,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(
        "the layer changed since you loaded it (revision {current}, you had {base}); reload and try again"
    )]
    Conflict { current: i64, base: i64 },
    #[error("dataset {0} not found")]
    NotFound(String),
}

pub trait FeatureStore: Send + Sync {
    fn dialect(&self) -> Dialect;
    fn list(&self) -> Result<Vec<DatasetRecord>>;
    fn get(&self, id: &str) -> Result<DatasetRecord>;
    /// Create an empty, unregistered table for a vector dataset (staging).
    fn create_table(&self, rec: &DatasetRecord) -> Result<()>;
    /// Bulk insert into a (staging or live) table; returns assigned fids. No history.
    fn insert(&self, rec: &DatasetRecord, feats: &[NewFeature]) -> Result<Vec<i64>>;
    /// Insert a batch into an unregistered table when the caller does not need the assigned IDs.
    fn insert_staged(&self, rec: &DatasetRecord, feats: &[NewFeature]) -> Result<()> {
        self.insert(rec, feats).map(|_| ())
    }
    /// Register a complete dataset (insert or replace its registry record).
    fn register(&self, rec: &DatasetRecord) -> Result<()>;
    /// Update registry metadata only (name, source/refresh state, lineage) without a revision bump.
    fn update_record(&self, rec: &DatasetRecord) -> Result<()>;
    /// Drop a dataset's table, registry record and history.
    fn drop_dataset(&self, id: &str) -> Result<()>;
    fn page(&self, rec: &DatasetRecord, req: &PageRequest) -> Result<Page>;
    /// Apply a patch atomically: checks `base_revision`, bumps the revision, records history.
    /// Returns the updated record.
    fn apply(
        &self,
        id: &str,
        base_revision: i64,
        patch: &Patch,
        mode: HistoryMode,
        lineage: Option<LineageStep>,
    ) -> Result<DatasetRecord>;
    fn history(&self, id: &str) -> Result<Vec<HistoryEntry>>;
    fn history_entry(&self, id: &str, seq: i64) -> Result<HistoryEntry>;
    /// Replace all rows of a dataset (service refresh) in one transaction, bumping the revision.
    fn replace_all(&self, rec: &DatasetRecord, feats: &[NewFeature]) -> Result<DatasetRecord>;
    /// [minx, miny, maxx, maxy] of all geometries in the dataset CRS.
    fn extent(&self, rec: &DatasetRecord) -> Result<Option<[f64; 4]>>;
}

// ------------------------------------------------------------------ shared SQL builders

pub fn literal(v: &Value, d: Dialect) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Bool(b) => match d {
            Dialect::Postgres => if *b { "TRUE" } else { "FALSE" }.into(),
            Dialect::Sqlite => if *b { "1" } else { "0" }.into(),
        },
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        other => format!("'{}'", other.to_string().replace('\'', "''")),
    }
}

/// WHERE clause and ORDER BY for a page request (no bbox; dialect-specific bbox is added by stores).
pub fn page_clauses(rec: &DatasetRecord, req: &PageRequest, d: Dialect) -> Result<(Vec<String>, String)> {
    let mut wh: Vec<String> = Vec::new();
    if let Some(f) = &req.filter_sql {
        wh.push(format!("({f})"));
    }
    if let Some(ids) = &req.fids {
        if ids.is_empty() {
            wh.push("1 = 0".into());
        } else {
            wh.push(format!(
                "{} IN ({})",
                qi("fid"),
                ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
            ));
        }
    }
    let (cmp, dir) = if req.desc { ("<", "DESC") } else { (">", "ASC") };
    let order = match &req.sort {
        Some(s) if s != "fid" => {
            if rec.field(s).is_none() {
                bail!("cannot sort by unknown field \"{s}\"");
            }
            let c = qi(s);
            if let Some(cur) = &req.after {
                if cur.value.is_null() {
                    wh.push(format!("({c} IS NULL AND {} {cmp} {})", qi("fid"), cur.fid));
                } else {
                    let v = literal(&cur.value, d);
                    wh.push(format!(
                        "({c} IS NULL OR {c} {cmp} {v} OR ({c} = {v} AND {} {cmp} {}))",
                        qi("fid"),
                        cur.fid
                    ));
                }
            }
            // NULLs last in both directions on both stores.
            format!("ORDER BY ({c} IS NULL) ASC, {c} {dir}, {} {dir}", qi("fid"))
        }
        _ => {
            if let Some(cur) = &req.after {
                wh.push(format!("{} {cmp} {}", qi("fid"), cur.fid));
            }
            format!("ORDER BY {} {dir}", qi("fid"))
        }
    };
    Ok((wh, order))
}

pub fn next_cursor(rec: &DatasetRecord, req: &PageRequest, rows: &[Feature], limit: usize) -> Option<Cursor> {
    if rows.len() < limit {
        return None;
    }
    let last = rows.last()?;
    let value = match &req.sort {
        Some(s) if s != "fid" => last.props.get(s).cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let _ = rec;
    Some(Cursor { value, fid: last.fid })
}

/// Convert a stored column value to JSON according to the field type.
pub fn typed(v: Value, ty: FieldType) -> Value {
    match (ty, &v) {
        (FieldType::Boolean, Value::Number(n)) => Value::Bool(n.as_i64().unwrap_or(0) != 0),
        _ => v,
    }
}

pub fn table(id: &str) -> String {
    qi(&table_name(id))
}

/// Validate that a patch only touches known fields with correctly typed values.
pub fn check_patch(rec: &DatasetRecord, patch: &Patch) -> Result<()> {
    let mut fields: Vec<FieldDef> = rec.fields.clone();
    for f in &patch.drop_fields {
        fields.retain(|x| x.name != f.name);
    }
    for f in &patch.add_fields {
        if fields.iter().any(|x| x.name.eq_ignore_ascii_case(&f.name)) || f.name == "fid" || f.name == "geom"
        {
            bail!("a field named \"{}\" already exists", f.name);
        }
        if f.name.trim().is_empty() || f.name.len() > 60 {
            bail!("field names must be 1–60 characters");
        }
        fields.push(f.clone());
    }
    for c in &patch.changes {
        if let Some(a) = &c.after {
            for (k, v) in &a.props {
                let Some(fd) = fields.iter().find(|x| &x.name == k) else { bail!("unknown field \"{k}\"") };
                crate::expr::coerce(v, fd.ty)
                    .map_err(|e| anyhow::anyhow!("feature {}: field \"{k}\": {e}", c.fid))?;
            }
        }
    }
    Ok(())
}
