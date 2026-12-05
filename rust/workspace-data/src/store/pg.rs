//! Hosted feature store on PostgreSQL/PostGIS (sqlx), scoped to one owner and project.
//!
//! Tables live in schema `userdata` (`userdata.ud_<id>`); the registry and history are the
//! `solvor_datasets` / `solvor_edits` tables created by the web API's migrations. The trait is
//! synchronous: call it from a blocking task; each method blocks on the runtime handle.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value};
use sqlx::{Connection, PgPool, Postgres, Row, Transaction, postgres::PgRow};
use tokio::runtime::Handle;

use super::{
    Change, FeatureStore, HistoryEntry, HistoryMode, Page, PageRequest, Patch, StoreError, check_patch,
    next_cursor, page_clauses,
};
use crate::{
    crs,
    expr::{Dialect, coerce},
    model::{DatasetKind, DatasetRecord, Feature, FieldType, LineageStep, NewFeature, now, qi, table_name},
};

pub struct PgStore {
    pool: PgPool,
    rt: Handle,
    owner: String,
    project: Option<String>,
}

fn tbl(id: &str) -> String {
    format!("userdata.{}", qi(&table_name(id)))
}

impl PgStore {
    pub fn new(pool: PgPool, rt: Handle, owner: &str, project: Option<&str>) -> Self {
        Self { pool, rt, owner: owner.into(), project: project.map(str::to_string) }
    }

    fn run<T>(&self, f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        self.rt.block_on(f)
    }

    async fn srid(tx: &mut Transaction<'_, Postgres>, rec: &DatasetRecord) -> Result<i32> {
        Ok(match rec.epsg {
            Some(code) => {
                let ok: Option<i32> = sqlx::query_scalar(
                    "SELECT srid FROM spatial_ref_sys WHERE auth_name = 'EPSG' AND auth_srid = $1",
                )
                .bind(code)
                .fetch_optional(&mut **tx)
                .await?;
                ok.unwrap_or(0)
            }
            None => 0,
        })
    }

    async fn read_record(
        tx: &mut Transaction<'_, Postgres>,
        owner: &str,
        id: &str,
        lock: bool,
    ) -> Result<DatasetRecord> {
        let sql = if lock {
            "SELECT record FROM solvor_datasets WHERE id = $1 AND owner_id = $2 FOR UPDATE"
        } else {
            "SELECT record FROM solvor_datasets WHERE id = $1 AND owner_id = $2"
        };
        let v: Option<Value> = sqlx::query_scalar(sql).bind(id).bind(owner).fetch_optional(&mut **tx).await?;
        let v = v.ok_or_else(|| StoreError::NotFound(id.into()))?;
        Ok(serde_json::from_value(v)?)
    }

    async fn write_record(&self, tx: &mut Transaction<'_, Postgres>, rec: &DatasetRecord) -> Result<()> {
        sqlx::query(
            "INSERT INTO solvor_datasets (id, owner_id, project_id, record) VALUES ($1, $2, $3, $4)
             ON CONFLICT (id) DO UPDATE SET record = EXCLUDED.record, updated_at = now()",
        )
        .bind(&rec.id)
        .bind(&self.owner)
        .bind(&self.project)
        .bind(serde_json::to_value(rec)?)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    fn select_list(rec: &DatasetRecord) -> String {
        let mut cols = vec![qi("fid"), format!("ST_AsBinary({}) AS geom", qi("geom"))];
        for f in &rec.fields {
            cols.push(match f.ty {
                FieldType::Date => format!("to_char({}, 'YYYY-MM-DD') AS {}", qi(&f.name), qi(&f.name)),
                FieldType::DateTime => {
                    format!(
                        "to_char({} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS {}",
                        qi(&f.name),
                        qi(&f.name)
                    )
                }
                _ => qi(&f.name),
            });
        }
        cols.join(", ")
    }

    fn row_to_feature(rec: &DatasetRecord, r: &PgRow) -> Result<Feature> {
        let fid: i64 = r.try_get(0)?;
        let wkb: Option<Vec<u8>> = r.try_get(1)?;
        let mut props = Map::new();
        for (i, f) in rec.fields.iter().enumerate() {
            let idx = i + 2;
            let v = match f.ty {
                FieldType::Integer => r.try_get::<Option<i64>, _>(idx)?.map(|x| Value::Number(x.into())),
                FieldType::Real => r
                    .try_get::<Option<f64>, _>(idx)?
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number),
                FieldType::Boolean => r.try_get::<Option<bool>, _>(idx)?.map(Value::Bool),
                FieldType::Text | FieldType::Date | FieldType::DateTime => {
                    r.try_get::<Option<String>, _>(idx)?.map(Value::String)
                }
            };
            props.insert(f.name.clone(), v.unwrap_or(Value::Null));
        }
        Ok(Feature { fid, wkb, props })
    }

    fn bind_cast(ty: FieldType, n: usize) -> String {
        match ty {
            FieldType::Date => format!("${n}::date"),
            FieldType::DateTime => format!("${n}::timestamptz"),
            _ => format!("${n}"),
        }
    }

    async fn insert_rows(
        tx: &mut Transaction<'_, Postgres>,
        rec: &DatasetRecord,
        srid: i32,
        feats: &[NewFeature],
    ) -> Result<Vec<i64>> {
        let mut out = Vec::with_capacity(feats.len());
        for f in feats {
            let mut cols = vec![];
            let mut vals = vec![];
            let mut n = 0;
            if f.fid.is_some() {
                n += 1;
                cols.push(qi("fid"));
                vals.push(format!("${n}"));
            }
            n += 1;
            cols.push(qi("geom"));
            vals.push(format!("ST_GeomFromWKB(${n}, {srid})"));
            for fd in &rec.fields {
                n += 1;
                cols.push(qi(&fd.name));
                vals.push(Self::bind_cast(fd.ty, n));
            }
            let sql = format!(
                "INSERT INTO {} ({}) VALUES ({}) RETURNING fid",
                tbl(&rec.id),
                cols.join(", "),
                vals.join(", ")
            );
            let mut q = sqlx::query_scalar::<_, i64>(&sql);
            if let Some(fid) = f.fid {
                q = q.bind(fid);
            }
            q = q.bind(f.wkb.clone());
            for fd in &rec.fields {
                let v = coerce(f.props.get(&fd.name).unwrap_or(&Value::Null), fd.ty)?;
                q = match fd.ty {
                    FieldType::Integer => q.bind(v.as_i64()),
                    FieldType::Real => q.bind(v.as_f64()),
                    FieldType::Boolean => q.bind(v.as_bool()),
                    _ => q.bind(v.as_str().map(str::to_string)),
                };
            }
            out.push(q.fetch_one(&mut **tx).await?);
        }
        Ok(out)
    }

    async fn sync_sequence(tx: &mut Transaction<'_, Postgres>, id: &str) -> Result<()> {
        let t = format!("userdata.{}", table_name(id));
        sqlx::query(&format!(
            "SELECT setval(pg_get_serial_sequence('{t}', 'fid'), GREATEST((SELECT COALESCE(MAX(fid), 0) FROM {}), 1))",
            tbl(id)
        ))
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    async fn extent_tx(tx: &mut Transaction<'_, Postgres>, id: &str) -> Result<Option<[f64; 4]>> {
        let r = sqlx::query(&format!(
            "SELECT ST_XMin(e), ST_YMin(e), ST_XMax(e), ST_YMax(e) FROM (SELECT ST_Extent(geom)::geometry AS e FROM {}) s",
            tbl(id)
        ))
        .fetch_one(&mut **tx)
        .await?;
        Ok(
            match (
                r.try_get::<Option<f64>, _>(0)?,
                r.try_get::<Option<f64>, _>(1)?,
                r.try_get::<Option<f64>, _>(2)?,
                r.try_get::<Option<f64>, _>(3)?,
            ) {
                (Some(a), Some(b), Some(c), Some(d)) => Some([a, b, c, d]),
                _ => None,
            },
        )
    }

    async fn refresh_counts(tx: &mut Transaction<'_, Postgres>, rec: &mut DatasetRecord) -> Result<()> {
        rec.feature_count = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {}", tbl(&rec.id)))
            .fetch_one(&mut **tx)
            .await?;
        rec.bbox = match Self::extent_tx(tx, &rec.id).await? {
            Some(e) => crs::bbox_to_wgs84(rec, e).ok(),
            None => None,
        };
        Ok(())
    }

    async fn apply_changes(
        tx: &mut Transaction<'_, Postgres>,
        rec: &DatasetRecord,
        srid: i32,
        changes: &[Change],
    ) -> Result<()> {
        for ch in changes {
            match (&ch.before, &ch.after) {
                (None, Some(a)) => {
                    let nf = NewFeature { fid: Some(ch.fid), wkb: a.wkb_bytes()?, props: a.props.clone() };
                    Self::insert_rows(tx, rec, srid, std::slice::from_ref(&nf)).await?;
                }
                (Some(_), None) => {
                    let n = sqlx::query(&format!("DELETE FROM {} WHERE fid = $1", tbl(&rec.id)))
                        .bind(ch.fid)
                        .execute(&mut **tx)
                        .await?;
                    if n.rows_affected() == 0 {
                        bail!("feature {} no longer exists", ch.fid);
                    }
                }
                (Some(_), Some(a)) => {
                    let wkb = a.wkb_bytes()?;
                    let mut sets = Vec::new();
                    let mut n = 0;
                    if wkb.is_some() {
                        n += 1;
                        sets.push(format!("geom = ST_GeomFromWKB(${n}, {srid})"));
                    }
                    let keys: Vec<&String> = a.props.keys().collect();
                    for k in &keys {
                        let fd = rec.field(k).ok_or_else(|| anyhow!("unknown field \"{k}\""))?;
                        n += 1;
                        sets.push(format!("{} = {}", qi(k), Self::bind_cast(fd.ty, n)));
                    }
                    if sets.is_empty() {
                        continue;
                    }
                    n += 1;
                    let sql = format!("UPDATE {} SET {} WHERE fid = ${n}", tbl(&rec.id), sets.join(", "));
                    let mut q = sqlx::query(&sql);
                    if let Some(w) = wkb {
                        q = q.bind(w);
                    }
                    for k in &keys {
                        let fd = rec.field(k).expect("checked");
                        let v = coerce(&a.props[*k], fd.ty)?;
                        q = match fd.ty {
                            FieldType::Integer => q.bind(v.as_i64()),
                            FieldType::Real => q.bind(v.as_f64()),
                            FieldType::Boolean => q.bind(v.as_bool()),
                            _ => q.bind(v.as_str().map(str::to_string)),
                        };
                    }
                    let res = q.bind(ch.fid).execute(&mut **tx).await?;
                    if res.rows_affected() == 0 {
                        bail!("feature {} no longer exists", ch.fid);
                    }
                }
                (None, None) => {}
            }
        }
        Ok(())
    }
}

impl FeatureStore for PgStore {
    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }

    fn list(&self) -> Result<Vec<DatasetRecord>> {
        self.run(async {
            let rows: Vec<Value> = sqlx::query_scalar(
                "SELECT record FROM solvor_datasets WHERE owner_id = $1 AND project_id IS NOT DISTINCT FROM $2 ORDER BY id",
            )
            .bind(&self.owner)
            .bind(&self.project)
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter().map(|v| Ok(serde_json::from_value(v)?)).collect()
        })
    }

    fn get(&self, id: &str) -> Result<DatasetRecord> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let r = Self::read_record(&mut tx, &self.owner, id, false).await?;
            tx.commit().await?;
            Ok(r)
        })
    }

    fn create_table(&self, rec: &DatasetRecord) -> Result<()> {
        if rec.kind != DatasetKind::Vector {
            return Ok(());
        }
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let srid = Self::srid(&mut tx, rec).await?;
            let mut cols =
                vec!["fid BIGSERIAL PRIMARY KEY".to_string(), format!("geom geometry(Geometry, {srid})")];
            cols.extend(rec.fields.iter().map(|f| format!("{} {}", qi(&f.name), f.ty.postgres())));
            sqlx::query(&format!("CREATE TABLE {} ({})", tbl(&rec.id), cols.join(", ")))
                .execute(&mut *tx)
                .await?;
            sqlx::query(&format!("CREATE INDEX ON {} USING GIST (geom)", tbl(&rec.id)))
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn insert(&self, rec: &DatasetRecord, feats: &[NewFeature]) -> Result<Vec<i64>> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let srid = Self::srid(&mut tx, rec).await?;
            let ids = Self::insert_rows(&mut tx, rec, srid, feats).await?;
            if feats.iter().any(|f| f.fid.is_some()) {
                Self::sync_sequence(&mut tx, &rec.id).await?;
            }
            tx.commit().await?;
            Ok(ids)
        })
    }

    fn insert_staged(&self, rec: &DatasetRecord, feats: &[NewFeature]) -> Result<()> {
        if feats.is_empty() {
            return Ok(());
        }
        if feats.iter().any(|f| f.fid.is_some()) {
            return self.insert(rec, feats).map(|_| ());
        }
        self.run(async {
            let mut conn = self.pool.acquire().await?;
            let mut tx = conn.begin().await?;
            let srid = Self::srid(&mut tx, rec).await?;
            let mut columns = vec![qi("geom")];
            let mut values = vec![format!("ST_GeomFromWKB(wkb, {srid})")];
            let mut params = vec!["$1::bytea[]".to_owned()];
            let mut aliases = vec!["wkb".to_owned()];
            for (i, field) in rec.fields.iter().enumerate() {
                let alias = format!("value_{i}");
                let ty = field.ty.postgres();
                let (param_ty, value) = match field.ty {
                    FieldType::Date | FieldType::DateTime => ("TEXT", format!("{alias}::{ty}")),
                    _ => (ty, alias.clone()),
                };
                columns.push(qi(&field.name));
                values.push(value);
                params.push(format!("${}::{param_ty}[]", i + 2));
                aliases.push(alias);
            }
            aliases.push("seq".to_owned());
            // Let the database assign the same IDs in input order. Only one round trip is
            // needed for this batch, with one parameter per column regardless of row count.
            let sql = format!(
                "INSERT INTO {} ({}) SELECT {} FROM unnest({}) WITH ORDINALITY AS input({}) ORDER BY seq",
                tbl(&rec.id),
                columns.join(", "),
                values.join(", "),
                params.join(", "),
                aliases.join(", "),
            );
            let mut q = sqlx::query(&sql).bind(feats.iter().map(|f| f.wkb.as_deref()).collect::<Vec<_>>());
            for field in &rec.fields {
                let values = feats
                    .iter()
                    .map(|f| coerce(f.props.get(&field.name).unwrap_or(&Value::Null), field.ty))
                    .collect::<Result<Vec<_>>>()?;
                q = match field.ty {
                    FieldType::Integer => q.bind(values.iter().map(Value::as_i64).collect::<Vec<_>>()),
                    FieldType::Real => q.bind(values.iter().map(Value::as_f64).collect::<Vec<_>>()),
                    FieldType::Boolean => q.bind(values.iter().map(Value::as_bool).collect::<Vec<_>>()),
                    _ => q.bind(values.iter().map(|v| v.as_str().map(str::to_owned)).collect::<Vec<_>>()),
                };
            }
            q.execute(&mut *tx).await?;
            tx.commit().await?;
            // Large batches can leave a several-megabyte write buffer on an idle connection.
            conn.shrink_buffers();
            Ok(())
        })
    }

    fn register(&self, rec: &DatasetRecord) -> Result<()> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let mut r = rec.clone();
            if r.kind == DatasetKind::Vector {
                Self::refresh_counts(&mut tx, &mut r).await?;
            }
            self.write_record(&mut tx, &r).await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn update_record(&self, rec: &DatasetRecord) -> Result<()> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let cur = Self::read_record(&mut tx, &self.owner, &rec.id, true).await?;
            let mut r = rec.clone();
            r.revision = cur.revision;
            r.fields = cur.fields;
            r.feature_count = cur.feature_count;
            r.updated_at = now();
            self.write_record(&mut tx, &r).await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn drop_dataset(&self, id: &str) -> Result<()> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            // Only the owner may drop a registered dataset; unregistered staging tables are dropped by id.
            let owned: Option<String> =
                sqlx::query_scalar("SELECT owner_id FROM solvor_datasets WHERE id = $1")
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await?;
            if owned.as_ref().is_some_and(|o| o != &self.owner) {
                bail!(StoreError::NotFound(id.into()));
            }
            sqlx::query(&format!("DROP TABLE IF EXISTS {}", tbl(id))).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM solvor_edits WHERE dataset = $1").bind(id).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM solvor_datasets WHERE id = $1").bind(id).execute(&mut *tx).await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn page(&self, rec: &DatasetRecord, req: &PageRequest) -> Result<Page> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            // Ownership check (records are owner-scoped).
            Self::read_record(&mut tx, &self.owner, &rec.id, false).await?;
            let srid = Self::srid(&mut tx, rec).await?;
            let limit = req.limit.clamp(1, 10_000);
            let bbox_clause = req.bbox.map(|b| {
                format!("geom && ST_MakeEnvelope({:?}, {:?}, {:?}, {:?}, {srid})", b[0], b[1], b[2], b[3])
            });
            let (mut wh, order) = page_clauses(rec, req, Dialect::Postgres)?;
            if let Some(b) = &bbox_clause {
                wh.push(b.clone());
            }
            let wsql = if wh.is_empty() { String::new() } else { format!("WHERE {}", wh.join(" AND ")) };
            let sql = format!(
                "SELECT {} FROM {} {wsql} {order} LIMIT {limit}",
                Self::select_list(rec),
                tbl(&rec.id)
            );
            let rows = sqlx::query(&sql)
                .fetch_all(&mut *tx)
                .await
                .with_context(|| format!("query failed: {sql}"))?;
            let rows: Vec<Feature> =
                rows.iter().map(|r| Self::row_to_feature(rec, r)).collect::<Result<_>>()?;
            let total = if req.with_total {
                let mut no_cursor = req.clone();
                no_cursor.after = None;
                let (mut wh, _) = page_clauses(rec, &no_cursor, Dialect::Postgres)?;
                if let Some(b) = bbox_clause {
                    wh.push(b);
                }
                let wsql = if wh.is_empty() { String::new() } else { format!("WHERE {}", wh.join(" AND ")) };
                Some(
                    sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {} {wsql}", tbl(&rec.id)))
                        .fetch_one(&mut *tx)
                        .await?,
                )
            } else {
                None
            };
            tx.commit().await?;
            let next = next_cursor(rec, req, &rows, limit);
            Ok(Page { rows, next, total })
        })
    }

    fn apply(
        &self,
        id: &str,
        base_revision: i64,
        patch: &Patch,
        mode: HistoryMode,
        lineage: Option<LineageStep>,
    ) -> Result<DatasetRecord> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let mut rec = Self::read_record(&mut tx, &self.owner, id, true).await?;
            if rec.revision != base_revision {
                return Err(StoreError::Conflict { current: rec.revision, base: base_revision }.into());
            }
            if rec.kind != DatasetKind::Vector {
                bail!("raster datasets cannot be edited");
            }
            check_patch(&rec, patch)?;
            for f in &patch.drop_fields {
                sqlx::query(&format!("ALTER TABLE {} DROP COLUMN {}", tbl(id), qi(&f.name))).execute(&mut *tx).await?;
                rec.fields.retain(|x| x.name != f.name);
            }
            for f in &patch.add_fields {
                sqlx::query(&format!("ALTER TABLE {} ADD COLUMN {} {}", tbl(id), qi(&f.name), f.ty.postgres())).execute(&mut *tx).await?;
                rec.fields.push(f.clone());
            }
            let srid = Self::srid(&mut tx, &rec).await?;
            Self::apply_changes(&mut tx, &rec, srid, &patch.changes).await?;
            Self::sync_sequence(&mut tx, id).await?;
            rec.revision += 1;
            rec.updated_at = now();
            if let Some(l) = lineage {
                rec.lineage.push(l);
            }
            Self::refresh_counts(&mut tx, &mut rec).await?;
            self.write_record(&mut tx, &rec).await?;
            match mode {
                HistoryMode::Push(label) => {
                    sqlx::query("DELETE FROM solvor_edits WHERE dataset = $1 AND state = 'undone'").bind(id).execute(&mut *tx).await?;
                    sqlx::query(
                        "INSERT INTO solvor_edits (dataset, revision, label, state, patch, features, created_at) VALUES ($1, $2, $3, 'done', $4, $5, $6)",
                    )
                    .bind(id)
                    .bind(rec.revision)
                    .bind(label)
                    .bind(serde_json::to_value(patch)?)
                    .bind(patch.changes.len() as i64)
                    .bind(now())
                    .execute(&mut *tx)
                    .await?;
                }
                HistoryMode::Undo(seq) => {
                    sqlx::query("UPDATE solvor_edits SET state = 'undone', revision = $2 WHERE seq = $1 AND dataset = $3")
                        .bind(seq)
                        .bind(rec.revision)
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
                HistoryMode::Redo(seq) => {
                    sqlx::query("UPDATE solvor_edits SET state = 'done', revision = $2 WHERE seq = $1 AND dataset = $3")
                        .bind(seq)
                        .bind(rec.revision)
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
                HistoryMode::None => {}
            }
            tx.commit().await?;
            Ok(rec)
        })
    }

    fn history(&self, id: &str) -> Result<Vec<HistoryEntry>> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            Self::read_record(&mut tx, &self.owner, id, false).await?;
            let rows = sqlx::query(
                "SELECT seq, dataset, revision, label, state, created_at, features, patch FROM solvor_edits WHERE dataset = $1 ORDER BY seq",
            )
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
            tx.commit().await?;
            rows.iter()
                .map(|r| {
                    Ok(HistoryEntry {
                        seq: r.try_get(0)?,
                        dataset: r.try_get(1)?,
                        revision: r.try_get(2)?,
                        label: r.try_get(3)?,
                        state: r.try_get(4)?,
                        created_at: r.try_get(5)?,
                        features: r.try_get::<i64, _>(6)? as usize,
                        patch: serde_json::from_value(r.try_get::<Value, _>(7)?).unwrap_or_default(),
                    })
                })
                .collect()
        })
    }

    fn history_entry(&self, id: &str, seq: i64) -> Result<HistoryEntry> {
        self.history(id)?
            .into_iter()
            .find(|h| h.seq == seq)
            .ok_or_else(|| anyhow!("history entry {seq} not found"))
    }

    fn replace_all(&self, rec: &DatasetRecord, feats: &[NewFeature]) -> Result<DatasetRecord> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let mut cur = Self::read_record(&mut tx, &self.owner, &rec.id, true).await?;
            sqlx::query(&format!("DELETE FROM {}", tbl(&rec.id))).execute(&mut *tx).await?;
            let srid = Self::srid(&mut tx, &cur).await?;
            Self::insert_rows(&mut tx, &cur, srid, feats).await?;
            cur.revision += 1;
            cur.updated_at = now();
            cur.lineage = rec.lineage.clone();
            cur.source = rec.source.clone();
            Self::refresh_counts(&mut tx, &mut cur).await?;
            self.write_record(&mut tx, &cur).await?;
            sqlx::query("DELETE FROM solvor_edits WHERE dataset = $1")
                .bind(&rec.id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(cur)
        })
    }

    fn extent(&self, rec: &DatasetRecord) -> Result<Option<[f64; 4]>> {
        self.run(async {
            let mut tx = self.pool.begin().await?;
            Self::read_record(&mut tx, &self.owner, &rec.id, false).await?;
            let e = Self::extent_tx(&mut tx, &rec.id).await?;
            tx.commit().await?;
            Ok(e)
        })
    }
}
