//! Desktop feature store: one GeoPackage per project (`projects/<id>/data.gpkg`).
//!
//! GDAL creates and drops tables (so `gpkg_contents`, the R-tree and its triggers are standard);
//! rusqlite does every read and write with bound parameters and real transactions. The R-tree
//! triggers call `ST_IsEmpty/ST_MinX/…`, which are registered on each connection.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    Dataset, DatasetOptions, DriverManager, GdalOpenFlags,
    spatial_ref::SpatialRef,
    vector::{LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
};
use rusqlite::{Connection, OptionalExtension, functions::FunctionFlags, params, types::Value as SqlValue};
use serde_json::{Map, Value};

use super::{
    Change, FeatureStore, HistoryEntry, HistoryMode, Page, PageRequest, Patch, StoreError, check_patch,
    next_cursor, page_clauses, table, typed,
};
use crate::{
    crs,
    expr::{Dialect, coerce},
    gpkgblob,
    model::{
        DatasetKind, DatasetRecord, Feature, FieldDef, FieldType, LineageStep, NewFeature, now, qi,
        table_name,
    },
};

/// Leftover import tables are dropped only when they have not changed for this long (6 hours).
const STAGING_MAX_AGE_DAYS: f64 = 0.25;

/// Leftovers are looked for once per data file and process (the first open).
fn first_open_in_process(path: &Path) -> bool {
    static SEEN: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
        std::sync::OnceLock::new();
    SEEN.get_or_init(Default::default).lock().map(|mut seen| seen.insert(path.to_path_buf())).unwrap_or(true)
}

/// Dataset tables without a record that have not changed for `min_age_days`.
fn orphan_tables(c: &Connection, min_age_days: f64) -> Result<Vec<String>> {
    let mut st = c.prepare(
        "SELECT table_name FROM gpkg_contents WHERE table_name LIKE 'ud\\_%' ESCAPE '\\'
         AND substr(table_name, 4) NOT IN (SELECT id FROM solvor_datasets)
         AND (last_change IS NULL OR julianday(last_change) < julianday('now') - ?1)",
    )?;
    let out = st.query_map([min_age_days], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(out)
}

pub struct GpkgStore {
    path: PathBuf,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS solvor_datasets (id TEXT PRIMARY KEY, record TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS solvor_edits (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    dataset TEXT NOT NULL,
    revision INTEGER NOT NULL,
    label TEXT NOT NULL,
    state TEXT NOT NULL,
    patch TEXT NOT NULL,
    features INTEGER NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS solvor_edits_dataset ON solvor_edits (dataset, seq);
";

fn register_functions(c: &Connection) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    let env = |ctx: &rusqlite::functions::Context| -> rusqlite::Result<Option<gpkgblob::Envelope>> {
        match ctx.get_raw(0) {
            rusqlite::types::ValueRef::Blob(b) => gpkgblob::blob_envelope(b)
                .map(|e| e.map(|e| [e[0], e[1], e[2], e[3]]))
                .map_err(|e| rusqlite::Error::UserFunctionError(e.into())),
            _ => Ok(None),
        }
    };
    c.create_scalar_function("ST_IsEmpty", 1, flags, move |ctx| Ok(env(ctx)?.is_none() as i64))?;
    c.create_scalar_function("ST_MinX", 1, flags, move |ctx| Ok(env(ctx)?.map(|e| e[0])))?;
    c.create_scalar_function("ST_MaxX", 1, flags, move |ctx| Ok(env(ctx)?.map(|e| e[1])))?;
    c.create_scalar_function("ST_MinY", 1, flags, move |ctx| Ok(env(ctx)?.map(|e| e[2])))?;
    c.create_scalar_function("ST_MaxY", 1, flags, move |ctx| Ok(env(ctx)?.map(|e| e[3])))?;
    Ok(())
}

fn ogr_type(t: FieldType) -> OGRFieldType::Type {
    match t {
        FieldType::Integer | FieldType::Boolean => OGRFieldType::OFTInteger64,
        FieldType::Real => OGRFieldType::OFTReal,
        FieldType::Text => OGRFieldType::OFTString,
        FieldType::Date => OGRFieldType::OFTDate,
        FieldType::DateTime => OGRFieldType::OFTDateTime,
    }
}

pub fn spatial_ref(rec: &DatasetRecord) -> Result<Option<SpatialRef>> {
    Ok(match rec.epsg {
        Some(code) => Some(SpatialRef::from_epsg(code as u32)?),
        None if !rec.crs_wkt.is_empty() => Some(SpatialRef::from_wkt(&rec.crs_wkt)?),
        None => None,
    })
}

fn sql_value(v: &Value, ty: FieldType) -> Result<SqlValue> {
    let v = coerce(v, ty)?;
    Ok(match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(b as i64),
        Value::Number(n) => match ty {
            FieldType::Real => SqlValue::Real(n.as_f64().unwrap_or(0.0)),
            _ => SqlValue::Integer(n.as_i64().unwrap_or(0)),
        },
        Value::String(s) => SqlValue::Text(s),
        other => SqlValue::Text(other.to_string()),
    })
}

fn json_value(v: rusqlite::types::ValueRef<'_>, ty: FieldType) -> Value {
    use rusqlite::types::ValueRef;
    let raw = match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Number(i.into()),
        ValueRef::Real(f) => serde_json::Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::String(hex::encode(b)),
    };
    let raw = match (ty, raw) {
        (FieldType::Real, Value::Number(n)) => {
            serde_json::Number::from_f64(n.as_f64().unwrap_or(0.0)).map(Value::Number).unwrap_or(Value::Null)
        }
        (_, r) => r,
    };
    typed(raw, ty)
}

/// GDAL's own SQLite connections wait for other writers too: jobs register results while the
/// UI reads and edits the same GeoPackage.
fn gdal_busy_timeout() {
    static BUSY: std::sync::Once = std::sync::Once::new();
    BUSY.call_once(|| {
        let _ = gdal::config::set_config_option("OGR_SQLITE_PRAGMA", "busy_timeout=15000");
    });
}

impl GpkgStore {
    /// Open (creating if needed) the project data GeoPackage.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        gdal_busy_timeout();
        let path = path.into();
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let drv = DriverManager::get_driver_by_name("GPKG")?;
            drv.create_vector_only(&path).with_context(|| format!("create {}", path.display()))?;
        }
        let s = Self { path };
        s.conn()?.execute_batch(SCHEMA)?;
        if first_open_in_process(&s.path) {
            s.cleanup_staging()?;
        }
        Ok(s)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn conn(&self) -> Result<Connection> {
        let c = Connection::open(&self.path)?;
        c.busy_timeout(std::time::Duration::from_secs(15))?;
        c.execute_batch("PRAGMA case_sensitive_like = ON; PRAGMA foreign_keys = ON;")?;
        register_functions(&c)?;
        Ok(c)
    }

    fn gdal_update(&self) -> Result<Dataset> {
        gdal_busy_timeout();
        Ok(Dataset::open_ex(
            &self.path,
            DatasetOptions {
                open_flags: GdalOpenFlags::GDAL_OF_UPDATE | GdalOpenFlags::GDAL_OF_VECTOR,
                ..Default::default()
            },
        )?)
    }

    /// Drop tables left behind by imports that never completed (crash during staging).
    ///
    /// A table being imported has no dataset record until the import finishes, so only tables
    /// untouched for [`STAGING_MAX_AGE_DAYS`] count as leftovers. The store is opened by the
    /// app and by analysis worker processes at any time; without the age rule, opening it during
    /// an import dropped the table being written and left a dataset without data.
    fn cleanup_staging(&self) -> Result<()> {
        let c = self.conn()?;
        let orphans = orphan_tables(&c, STAGING_MAX_AGE_DAYS)?;
        drop(c);
        for t in orphans {
            self.gdal_drop_table(&t)?;
        }
        Ok(())
    }

    fn gdal_drop_table(&self, table: &str) -> Result<()> {
        let ds = self.gdal_update()?;
        let idx = (0..ds.layer_count()).find(|&i| ds.layer(i).map(|l| l.name() == table).unwrap_or(false));
        if let Some(i) = idx {
            // SAFETY: valid open dataset handle and in-range layer index.
            let err = unsafe { gdal_sys::GDALDatasetDeleteLayer(ds.c_dataset(), i as i32) };
            if err != gdal_sys::OGRErr::OGRERR_NONE {
                bail!("could not drop table {table}");
            }
        }
        Ok(())
    }

    fn srs_id(c: &Connection, table: &str) -> Result<i32> {
        Ok(c.query_row("SELECT srs_id FROM gpkg_geometry_columns WHERE table_name = ?1", [table], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or(0))
    }

    fn read_record(c: &Connection, id: &str) -> Result<DatasetRecord> {
        let s: Option<String> =
            c.query_row("SELECT record FROM solvor_datasets WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        let s = s.ok_or_else(|| StoreError::NotFound(id.into()))?;
        Ok(serde_json::from_str(&s)?)
    }

    fn write_record(c: &Connection, rec: &DatasetRecord) -> Result<()> {
        c.execute(
            "INSERT INTO solvor_datasets (id, record) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET record = excluded.record",
            params![rec.id, serde_json::to_string(rec)?],
        )?;
        Ok(())
    }

    fn select_list(rec: &DatasetRecord) -> String {
        let mut cols = vec![qi("fid"), qi("geom")];
        cols.extend(rec.fields.iter().map(|f| qi(&f.name)));
        cols.join(", ")
    }

    fn row_to_feature(rec: &DatasetRecord, r: &rusqlite::Row) -> rusqlite::Result<Feature> {
        let fid: i64 = r.get(0)?;
        let wkb = match r.get_ref(1)? {
            rusqlite::types::ValueRef::Blob(b) => gpkgblob::decode(b).ok(),
            _ => None,
        };
        let mut props = Map::new();
        for (i, f) in rec.fields.iter().enumerate() {
            props.insert(f.name.clone(), json_value(r.get_ref(i + 2)?, f.ty));
        }
        Ok(Feature { fid, wkb, props })
    }

    fn insert_rows(
        tx: &Connection,
        rec: &DatasetRecord,
        srs_id: i32,
        feats: &[NewFeature],
    ) -> Result<Vec<i64>> {
        let names: Vec<String> = rec.fields.iter().map(|f| qi(&f.name)).collect();
        let sql_auto = format!(
            "INSERT INTO {} ({}{}) VALUES (?1{})",
            table(&rec.id),
            qi("geom"),
            names.iter().map(|n| format!(", {n}")).collect::<String>(),
            (0..names.len()).map(|i| format!(", ?{}", i + 2)).collect::<String>()
        );
        let sql_fid = format!(
            "INSERT INTO {} ({}, {}{}) VALUES (?1, ?2{})",
            table(&rec.id),
            qi("fid"),
            qi("geom"),
            names.iter().map(|n| format!(", {n}")).collect::<String>(),
            (0..names.len()).map(|i| format!(", ?{}", i + 3)).collect::<String>()
        );
        let mut auto = tx.prepare_cached(&sql_auto)?;
        let mut with_fid = tx.prepare_cached(&sql_fid)?;
        let mut out = Vec::with_capacity(feats.len());
        for f in feats {
            let geom = match &f.wkb {
                Some(w) => SqlValue::Blob(gpkgblob::encode(w, srs_id)?),
                None => SqlValue::Null,
            };
            let mut vals: Vec<SqlValue> = Vec::with_capacity(rec.fields.len() + 2);
            if let Some(fid) = f.fid {
                vals.push(SqlValue::Integer(fid));
            }
            vals.push(geom);
            for fd in &rec.fields {
                vals.push(sql_value(f.props.get(&fd.name).unwrap_or(&Value::Null), fd.ty)?);
            }
            if f.fid.is_some() {
                with_fid.execute(rusqlite::params_from_iter(vals))?;
            } else {
                auto.execute(rusqlite::params_from_iter(vals))?;
            }
            out.push(tx.last_insert_rowid());
        }
        Ok(out)
    }

    fn count(c: &Connection, id: &str) -> Result<i64> {
        Ok(c.query_row(&format!("SELECT COUNT(*) FROM {}", table(id)), [], |r| r.get(0))?)
    }

    fn rtree(id: &str) -> String {
        qi(&format!("rtree_{}_geom", table_name(id)))
    }

    fn extent_conn(c: &Connection, id: &str) -> Result<Option<[f64; 4]>> {
        let r: (Option<f64>, Option<f64>, Option<f64>, Option<f64>) = c.query_row(
            &format!("SELECT MIN(minx), MIN(miny), MAX(maxx), MAX(maxy) FROM {}", Self::rtree(id)),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        Ok(match r {
            (Some(a), Some(b), Some(c2), Some(d)) => Some([a, b, c2, d]),
            _ => None,
        })
    }

    fn refresh_counts(c: &Connection, rec: &mut DatasetRecord) -> Result<()> {
        rec.feature_count = Self::count(c, &rec.id)?;
        rec.bbox = match Self::extent_conn(c, &rec.id)? {
            Some(e) => crs::bbox_to_wgs84(rec, e).ok(),
            None => None,
        };
        Ok(())
    }

    fn apply_changes(tx: &Connection, rec: &DatasetRecord, srs_id: i32, changes: &[Change]) -> Result<()> {
        for ch in changes {
            match (&ch.before, &ch.after) {
                (None, Some(a)) => {
                    let nf = NewFeature { fid: Some(ch.fid), wkb: a.wkb_bytes()?, props: a.props.clone() };
                    Self::insert_rows(tx, rec, srs_id, std::slice::from_ref(&nf))?;
                }
                (Some(_), None) => {
                    let n =
                        tx.execute(&format!("DELETE FROM {} WHERE fid = ?1", table(&rec.id)), [ch.fid])?;
                    if n == 0 {
                        bail!("feature {} no longer exists", ch.fid);
                    }
                }
                (Some(_), Some(a)) => {
                    let mut sets = Vec::new();
                    let mut vals: Vec<SqlValue> = Vec::new();
                    if let Some(w) = a.wkb_bytes()? {
                        sets.push(format!("{} = ?{}", qi("geom"), vals.len() + 1));
                        vals.push(SqlValue::Blob(gpkgblob::encode(&w, srs_id)?));
                    }
                    for (k, v) in &a.props {
                        let fd = rec.field(k).ok_or_else(|| anyhow!("unknown field \"{k}\""))?;
                        sets.push(format!("{} = ?{}", qi(k), vals.len() + 1));
                        vals.push(sql_value(v, fd.ty)?);
                    }
                    if sets.is_empty() {
                        continue;
                    }
                    vals.push(SqlValue::Integer(ch.fid));
                    let n = tx.execute(
                        &format!(
                            "UPDATE {} SET {} WHERE fid = ?{}",
                            table(&rec.id),
                            sets.join(", "),
                            vals.len()
                        ),
                        rusqlite::params_from_iter(vals),
                    )?;
                    if n == 0 {
                        bail!("feature {} no longer exists", ch.fid);
                    }
                }
                (None, None) => {}
            }
        }
        Ok(())
    }
}

impl FeatureStore for GpkgStore {
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }

    fn list(&self) -> Result<Vec<DatasetRecord>> {
        let c = self.conn()?;
        let mut st = c.prepare("SELECT record FROM solvor_datasets ORDER BY id")?;
        let rows: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        rows.iter().map(|s| Ok(serde_json::from_str(s)?)).collect()
    }

    fn get(&self, id: &str) -> Result<DatasetRecord> {
        Self::read_record(&self.conn()?, id)
    }

    fn create_table(&self, rec: &DatasetRecord) -> Result<()> {
        if rec.kind != DatasetKind::Vector {
            return Ok(());
        }
        let mut ds = self.gdal_update()?;
        let srs = spatial_ref(rec)?;
        let name = table_name(&rec.id);
        let layer = ds.create_layer(LayerOptions {
            name: &name,
            srs: srs.as_ref(),
            ty: OGRwkbGeometryType::wkbUnknown,
            options: Some(&["GEOMETRY_NAME=geom", "FID=fid", "SPATIAL_INDEX=YES"]),
        })?;
        let defs: Vec<(&str, OGRFieldType::Type)> =
            rec.fields.iter().map(|f| (f.name.as_str(), ogr_type(f.ty))).collect();
        layer.create_defn_fields(&defs)?;
        Ok(())
    }

    fn insert(&self, rec: &DatasetRecord, feats: &[NewFeature]) -> Result<Vec<i64>> {
        let mut c = self.conn()?;
        let srs_id = Self::srs_id(&c, &table_name(&rec.id))?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let ids = Self::insert_rows(&tx, rec, srs_id, feats)?;
        tx.commit()?;
        Ok(ids)
    }

    fn register(&self, rec: &DatasetRecord) -> Result<()> {
        let mut c = self.conn()?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut r = rec.clone();
        if r.kind == DatasetKind::Vector {
            Self::refresh_counts(&tx, &mut r)?;
        }
        Self::write_record(&tx, &r)?;
        tx.commit()?;
        Ok(())
    }

    fn update_record(&self, rec: &DatasetRecord) -> Result<()> {
        let mut c = self.conn()?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let cur = Self::read_record(&tx, &rec.id)?;
        let mut r = rec.clone();
        // Never move data-derived fields backwards.
        r.revision = cur.revision;
        r.fields = cur.fields;
        r.feature_count = cur.feature_count;
        r.updated_at = now();
        Self::write_record(&tx, &r)?;
        tx.commit()?;
        Ok(())
    }

    fn drop_dataset(&self, id: &str) -> Result<()> {
        let rec = self.get(id).ok();
        if rec.as_ref().is_none_or(|r| r.kind == DatasetKind::Vector) {
            self.gdal_drop_table(&table_name(id))?;
        }
        let c = self.conn()?;
        c.execute("DELETE FROM solvor_datasets WHERE id = ?1", [id])?;
        c.execute("DELETE FROM solvor_edits WHERE dataset = ?1", [id])?;
        Ok(())
    }

    fn page(&self, rec: &DatasetRecord, req: &PageRequest) -> Result<Page> {
        let c = self.conn()?;
        let limit = req.limit.clamp(1, 10_000);
        let bbox_clause = req.bbox.map(|b| {
            format!(
                "{} IN (SELECT id FROM {} WHERE maxx >= {:?} AND minx <= {:?} AND maxy >= {:?} AND miny <= {:?})",
                qi("fid"),
                Self::rtree(&rec.id),
                b[0],
                b[2],
                b[1],
                b[3]
            )
        });
        let (mut wh, order) = page_clauses(rec, req, Dialect::Sqlite)?;
        if let Some(b) = &bbox_clause {
            wh.push(b.clone());
        }
        let wsql = if wh.is_empty() { String::new() } else { format!("WHERE {}", wh.join(" AND ")) };
        let sql =
            format!("SELECT {} FROM {} {wsql} {order} LIMIT {limit}", Self::select_list(rec), table(&rec.id));
        let mut st = c.prepare(&sql).with_context(|| format!("query failed: {sql}"))?;
        let rows: Vec<Feature> =
            st.query_map([], |r| Self::row_to_feature(rec, r))?.collect::<rusqlite::Result<_>>()?;
        let total = if req.with_total {
            let mut no_cursor = req.clone();
            no_cursor.after = None;
            let (mut wh, _) = page_clauses(rec, &no_cursor, Dialect::Sqlite)?;
            if let Some(b) = bbox_clause {
                wh.push(b);
            }
            let wsql = if wh.is_empty() { String::new() } else { format!("WHERE {}", wh.join(" AND ")) };
            Some(c.query_row(&format!("SELECT COUNT(*) FROM {} {wsql}", table(&rec.id)), [], |r| r.get(0))?)
        } else {
            None
        };
        let next = next_cursor(rec, req, &rows, limit);
        Ok(Page { rows, next, total })
    }

    fn apply(
        &self,
        id: &str,
        base_revision: i64,
        patch: &Patch,
        mode: HistoryMode,
        lineage: Option<LineageStep>,
    ) -> Result<DatasetRecord> {
        let mut c = self.conn()?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut rec = Self::read_record(&tx, id)?;
        if rec.revision != base_revision {
            return Err(StoreError::Conflict { current: rec.revision, base: base_revision }.into());
        }
        if rec.kind != DatasetKind::Vector {
            bail!("raster datasets cannot be edited");
        }
        check_patch(&rec, patch)?;
        let t = table(id);
        for f in &patch.drop_fields {
            tx.execute(&format!("ALTER TABLE {t} DROP COLUMN {}", qi(&f.name)), [])?;
            rec.fields.retain(|x| x.name != f.name);
        }
        for f in &patch.add_fields {
            tx.execute(&format!("ALTER TABLE {t} ADD COLUMN {} {}", qi(&f.name), f.ty.sqlite()), [])?;
            rec.fields.push(f.clone());
        }
        let srs_id = Self::srs_id(&tx, &table_name(id))?;
        Self::apply_changes(&tx, &rec, srs_id, &patch.changes)?;
        rec.revision += 1;
        rec.updated_at = now();
        if let Some(l) = lineage {
            rec.lineage.push(l);
        }
        Self::refresh_counts(&tx, &mut rec)?;
        Self::write_record(&tx, &rec)?;
        match mode {
            HistoryMode::Push(label) => {
                tx.execute("DELETE FROM solvor_edits WHERE dataset = ?1 AND state = 'undone'", [id])?;
                tx.execute(
                    "INSERT INTO solvor_edits (dataset, revision, label, state, patch, features, created_at)
                     VALUES (?1, ?2, ?3, 'done', ?4, ?5, ?6)",
                    params![
                        id,
                        rec.revision,
                        label,
                        serde_json::to_string(patch)?,
                        patch.changes.len() as i64,
                        now()
                    ],
                )?;
            }
            HistoryMode::Undo(seq) => {
                tx.execute(
                    "UPDATE solvor_edits SET state = 'undone', revision = ?2 WHERE seq = ?1",
                    params![seq, rec.revision],
                )?;
            }
            HistoryMode::Redo(seq) => {
                tx.execute(
                    "UPDATE solvor_edits SET state = 'done', revision = ?2 WHERE seq = ?1",
                    params![seq, rec.revision],
                )?;
            }
            HistoryMode::None => {}
        }
        tx.commit()?;
        Ok(rec)
    }

    fn history(&self, id: &str) -> Result<Vec<HistoryEntry>> {
        let c = self.conn()?;
        let mut st = c.prepare(
            "SELECT seq, dataset, revision, label, state, created_at, features, patch FROM solvor_edits WHERE dataset = ?1 ORDER BY seq",
        )?;
        let rows = st
            .query_map([id], |r| {
                Ok(HistoryEntry {
                    seq: r.get(0)?,
                    dataset: r.get(1)?,
                    revision: r.get(2)?,
                    label: r.get(3)?,
                    state: r.get(4)?,
                    created_at: r.get(5)?,
                    features: r.get::<_, i64>(6)? as usize,
                    patch: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    fn history_entry(&self, id: &str, seq: i64) -> Result<HistoryEntry> {
        self.history(id)?
            .into_iter()
            .find(|h| h.seq == seq)
            .ok_or_else(|| anyhow!("history entry {seq} not found"))
    }

    fn replace_all(&self, rec: &DatasetRecord, feats: &[NewFeature]) -> Result<DatasetRecord> {
        let mut c = self.conn()?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut cur = Self::read_record(&tx, &rec.id)?;
        tx.execute(&format!("DELETE FROM {}", table(&rec.id)), [])?;
        let srs_id = Self::srs_id(&tx, &table_name(&rec.id))?;
        Self::insert_rows(&tx, &cur, srs_id, feats)?;
        cur.revision += 1;
        cur.updated_at = now();
        cur.lineage = rec.lineage.clone();
        cur.source = rec.source.clone();
        Self::refresh_counts(&tx, &mut cur)?;
        Self::write_record(&tx, &cur)?;
        tx.execute("DELETE FROM solvor_edits WHERE dataset = ?1", [&rec.id])?;
        tx.commit()?;
        Ok(cur)
    }

    fn extent(&self, rec: &DatasetRecord) -> Result<Option<[f64; 4]>> {
        Self::extent_conn(&self.conn()?, &rec.id)
    }
}

impl FieldDef {
    pub fn new(name: &str, ty: FieldType) -> Self {
        Self { name: name.into(), ty }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_tables_without_a_record_are_leftovers() {
        let dir = std::env::temp_dir().join(format!("sgis-staging-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = GpkgStore::open(dir.join("data.gpkg")).unwrap();
        let c = store.conn().unwrap();
        c.execute_batch(
            "INSERT INTO gpkg_contents (table_name, data_type, identifier, last_change)
               VALUES ('ud_importing', 'features', 'ud_importing', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'));
             INSERT INTO gpkg_contents (table_name, data_type, identifier, last_change)
               VALUES ('ud_crashed', 'features', 'ud_crashed', '2020-01-01T00:00:00.000Z');",
        )
        .unwrap();
        assert_eq!(orphan_tables(&c, STAGING_MAX_AGE_DAYS).unwrap(), vec!["ud_crashed".to_string()]);
        drop(c);
        std::fs::remove_dir_all(&dir).ok();
    }
}
