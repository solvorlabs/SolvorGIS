//! Build or inspect a place-search index (used by pipelines/public-data/build_dataset.py).
//!
//!   solvor-location-index build --pbf <extract.osm.pbf> --out <index.sqlite> --region <name>
//!       --bbox <w,s,e,n> --revision <osm revision> --timestamp <iso> --sha256 <source digest>
//!   solvor-location-index meta <index.sqlite>
//!   solvor-location-index search <index.sqlite> <query> [lon,lat]

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use solvor_workspace_data::location::{
    index::{self, IndexMeta},
    search::{SearchIndex, SearchQuery},
};

fn arg(args: &[String], name: &str) -> Result<String> {
    let i = args.iter().position(|a| a == name).with_context(|| format!("missing {name}"))?;
    args.get(i + 1).cloned().with_context(|| format!("missing value for {name}"))
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("build") => {
            let bbox: Vec<f64> =
                arg(&args, "--bbox")?.split(',').map(|v| v.trim().parse()).collect::<Result<_, _>>()?;
            let [w, s, e, n] = bbox.as_slice() else { bail!("--bbox needs w,s,e,n") };
            let meta = IndexMeta {
                region: arg(&args, "--region")?,
                bbox: [*w, *s, *e, *n],
                osm_revision: arg(&args, "--revision")?,
                osm_timestamp: arg(&args, "--timestamp")?,
                source_sha256: arg(&args, "--sha256")?,
            };
            let t0 = std::time::Instant::now();
            let stats = index::build(
                &PathBuf::from(arg(&args, "--pbf")?),
                &PathBuf::from(arg(&args, "--out")?),
                &meta,
            )?;
            let mut v = serde_json::to_value(&stats)?;
            v["seconds"] = serde_json::json!((t0.elapsed().as_secs_f64() * 10.0).round() / 10.0);
            v["schemaVersion"] = serde_json::json!(index::SCHEMA_VERSION);
            println!("{}", serde_json::to_string(&v)?);
        }
        Some("meta") => {
            let p = args.get(1).context("index path")?;
            println!("{}", serde_json::to_string(&index::read_meta(&PathBuf::from(p))?)?);
        }
        Some("search") => {
            let p = args.get(1).context("index path")?;
            let q = args.get(2).context("query")?;
            let near = args.get(3).and_then(|s| {
                let v: Vec<f64> = s.split(',').filter_map(|x| x.parse().ok()).collect();
                (v.len() == 2).then(|| [v[0], v[1]])
            });
            let idx = SearchIndex::open(&PathBuf::from(p), None, "cli")?;
            let r = idx
                .search(&SearchQuery { q: q.clone(), near, ..Default::default() })
                .map_err(|e| anyhow::anyhow!(e))?;
            println!("{}", serde_json::to_string_pretty(&r)?);
        }
        _ => bail!("usage: solvor-location-index build|meta|search …"),
    }
    Ok(())
}
