//! Derived datasets: reprojection (with the recorded PROJ pipeline) and working copies of public
//! datasets. Sources are never modified; the new dataset carries the source lineage plus the
//! derivation step.

use anyhow::{Result, bail};
use serde_json::json;

use crate::{
    crs::{self, Transformer, crs_definition},
    import::new_record,
    model::{DatasetKind, DatasetRecord, LineageStep, NewFeature},
    query::scan,
    store::FeatureStore,
};

/// Reproject a vector dataset into a new dataset in `target` ("EPSG:n" or WKT).
pub fn reproject(
    store: &dyn FeatureStore,
    id: &str,
    target: &str,
    name: Option<String>,
) -> Result<DatasetRecord> {
    let src = store.get(id)?;
    if src.kind != DatasetKind::Vector {
        bail!(
            "only vector layers can be reprojected in this version; export the raster with a target CRS instead"
        );
    }
    let dst_crs = crs::parse_user_crs(target)?;
    let dst_def = dst_crs.epsg.map(|e| format!("EPSG:{e}")).unwrap_or_else(|| dst_crs.wkt.clone());
    let t = Transformer::new(&crs_definition(&src), &dst_def, src.bbox)?;
    let label = dst_crs.epsg.map(|e| format!("EPSG:{e}")).unwrap_or_else(|| dst_crs.name.clone());
    let mut rec = new_record(
        &name.unwrap_or_else(|| format!("{} ({label})", src.name)),
        DatasetKind::Vector,
        &dst_crs,
        src.fields.clone(),
    );
    rec.geometry_type = src.geometry_type.clone();
    rec.lineage = src.lineage.clone();
    rec.lineage.push(LineageStep::new(
        "derive",
        json!({"from": src.id, "fromName": src.name, "fromRevision": src.revision}),
    ));
    rec.lineage.push(LineageStep::new("reproject", serde_json::to_value(&t.info)?));
    store.create_table(&rec)?;
    let res = (|| -> Result<()> {
        let mut batch = Vec::with_capacity(1000);
        let mut err = None;
        scan(store, &src, None, None, |f| {
            let wkb = match &f.wkb {
                Some(w) => match t.wkb(w) {
                    Ok(x) => Some(x),
                    Err(e) => {
                        err = Some(anyhow::anyhow!("feature {}: {e}", f.fid));
                        return Ok(false);
                    }
                },
                None => None,
            };
            batch.push(NewFeature { fid: Some(f.fid), wkb, props: f.props });
            if batch.len() >= 1000 {
                store.insert(&rec, &batch)?;
                batch.clear();
            }
            Ok(true)
        })?;
        if let Some(e) = err {
            return Err(e);
        }
        if !batch.is_empty() {
            store.insert(&rec, &batch)?;
        }
        store.register(&rec)
    })();
    if let Err(e) = res {
        let _ = store.drop_dataset(&rec.id);
        return Err(e);
    }
    store.get(&rec.id)
}

/// Turn an imported dataset's first lineage step into a "copy" of a pinned public dataset.
pub fn mark_public_copy(
    store: &dyn FeatureStore,
    id: &str,
    logical_id: &str,
    dataset: &str,
    version: &str,
) -> Result<DatasetRecord> {
    let mut rec = store.get(id)?;
    if let Some(first) = rec.lineage.first_mut() {
        first.op = "copy".into();
        first.detail.insert("publicDataset".into(), json!(logical_id));
        first.detail.insert("dataSet".into(), json!(dataset));
        first.detail.insert("version".into(), json!(version));
        first.detail.insert("note".into(), json!("working copy; the pinned public source is unchanged"));
    }
    store.update_record(&rec)?;
    store.get(id)
}
