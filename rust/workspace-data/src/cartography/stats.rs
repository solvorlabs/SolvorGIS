//! Field summaries (for classification) and aggregates (for charts).
//!
//! * **Summaries** read every row up to [`MAX_ROWS`]; numeric fields return exact count, nulls,
//!   min, max and mean plus an ascending sample of at most [`SAMPLE`] values (evenly spaced over
//!   the sorted values, ends kept). `sampled` says whether classes computed from it are based on
//!   a sample. Text fields return the most frequent values with counts.
//! * **Aggregates** group rows by category (bar), by equal-width bins of a numeric field
//!   (histogram, the last bin includes its upper edge) or by ordered x values (line), with
//!   count/sum/mean/min/max of a value field. Every row carries the typed conditions that select
//!   exactly its features, so a chart click filters the map with the same semantics. `fids`
//!   restricts an aggregate to a selection (the linked overlay series).

use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    source::Source,
    style::{Condition, test_condition, value_string},
};

pub const MAX_ROWS: u64 = 500_000;
pub const SAMPLE: usize = 5_000;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FieldSummary {
    pub field: String,
    /// numeric | text
    pub kind: String,
    pub rows: u64,
    pub count: u64,
    pub nulls: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean: Option<f64>,
    pub distinct: u64,
    /// Most frequent values (text, or numeric with few distinct values), descending count.
    pub categories: Vec<(String, u64)>,
    /// Ascending numeric sample (all values when not sampled).
    pub sample: Vec<f64>,
    pub sampled: bool,
    pub truncated: bool,
}

fn as_num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        Value::Bool(b) => Some(*b as i64 as f64),
        _ => None,
    }
}

fn is_null(v: Option<&Value>) -> bool {
    matches!(v, None | Some(Value::Null))
}

/// Summary of one field (or of `field / normalize_by`, as a choropleth classifies it: rows whose
/// denominator is missing or zero count as no data).
pub fn summarize(
    src: &Source,
    field: &str,
    normalize_by: Option<&str>,
    filter: &[Condition],
) -> Result<FieldSummary> {
    let mut rows = 0u64;
    let mut nulls = 0u64;
    let mut nums: Vec<f64> = Vec::new();
    let mut texts = 0u64;
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut truncated = false;
    let mut saw_field = false;
    let fields =
        std::iter::once(field).chain(normalize_by).chain(filter.iter().map(|c| c.field.as_str())).collect();
    src.scan_fields(None, false, Some(&fields), &mut |_, p, _| {
        if !filter.iter().all(|c| test_condition(c, p)) {
            return Ok(true);
        }
        rows += 1;
        if rows > MAX_ROWS {
            truncated = true;
            return Ok(false);
        }
        saw_field |= p.contains_key(field);
        let ratio;
        let v = match normalize_by {
            None => p.get(field),
            Some(n) => {
                let r = p
                    .get(field)
                    .and_then(as_num)
                    .zip(p.get(n).and_then(as_num))
                    .filter(|(_, d)| *d != 0.0)
                    .map(|(a, d)| a / d);
                ratio = r.and_then(serde_json::Number::from_f64).map(Value::Number);
                ratio.as_ref()
            }
        };
        if is_null(v) {
            nulls += 1;
            return Ok(true);
        }
        let v = v.expect("not null");
        match (v, as_num(v)) {
            (Value::Number(_), Some(x)) | (Value::Bool(_), Some(x)) => nums.push(x),
            (Value::String(_), _) => texts += 1,
            _ => texts += 1,
        }
        let key = value_string(v);
        if counts.len() < 10_000 || counts.contains_key(&key) {
            *counts.entry(key).or_default() += 1;
        }
        Ok(true)
    })?;
    if rows > 0 && !saw_field && nulls == rows {
        bail!("the layer has no field “{field}”");
    }
    let rows = rows.min(MAX_ROWS);
    let numeric = !nums.is_empty() && texts == 0;
    nums.sort_by(f64::total_cmp);
    let count = rows - nulls;
    let mut cats: Vec<(String, u64)> = counts.into_iter().collect();
    let distinct = cats.len() as u64;
    cats.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    cats.truncate(100);
    let (sample, sampled) = if nums.len() > SAMPLE {
        let n = nums.len();
        (
            (0..SAMPLE)
                .map(|i| nums[((i * (n - 1)) as f64 / (SAMPLE - 1) as f64).round() as usize])
                .collect(),
            true,
        )
    } else {
        (nums.clone(), false)
    };
    Ok(FieldSummary {
        field: field.into(),
        kind: if numeric { "numeric" } else { "text" }.into(),
        rows,
        count,
        nulls,
        min: numeric.then(|| nums[0]),
        max: numeric.then(|| nums[nums.len() - 1]),
        mean: numeric.then(|| nums.iter().sum::<f64>() / nums.len() as f64),
        distinct,
        categories: cats,
        sample: if numeric { sample } else { vec![] },
        sampled: numeric && sampled,
        truncated,
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregateRequest {
    /// bar | line | histogram
    pub r#type: String,
    pub field: String,
    /// count | sum | mean | min | max
    #[serde(default)]
    pub value_op: Option<String>,
    #[serde(default)]
    pub value_field: Option<String>,
    #[serde(default)]
    pub bins: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
    /// Rows must meet every condition (a cross-filter from another chart).
    #[serde(default)]
    pub filter: Vec<Condition>,
    /// Only these features (a selection).
    #[serde(default)]
    pub fids: Option<Vec<i64>>,
    /// [w, s, e, n] in EPSG:4326 (the map view).
    #[serde(default)]
    pub bbox: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AggregateRow {
    pub key: String,
    pub label: String,
    pub count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// Conditions that select exactly this row's features.
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Aggregate {
    pub rows: Vec<AggregateRow>,
    pub total: u64,
    pub nulls: u64,
    /// Rows past `limit` merged into "Other" (bar) — their count.
    pub other: u64,
    pub value_op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_field: Option<String>,
    pub truncated: bool,
}

#[derive(Default, Clone)]
struct Acc {
    count: u64,
    n: u64,
    sum: f64,
    min: Option<f64>,
    max: Option<f64>,
}

impl Acc {
    fn add(&mut self, v: Option<f64>) {
        self.count += 1;
        if let Some(x) = v {
            self.n += 1;
            self.sum += x;
            self.min = Some(self.min.map_or(x, |m| m.min(x)));
            self.max = Some(self.max.map_or(x, |m| m.max(x)));
        }
    }
    fn value(&self, op: &str) -> Option<f64> {
        match op {
            "count" => Some(self.count as f64),
            "sum" => Some(self.sum),
            "mean" => (self.n > 0).then(|| self.sum / self.n as f64),
            "min" => self.min,
            "max" => self.max,
            _ => None,
        }
    }
}

fn cond(field: &str, op: &str, value: Value) -> Condition {
    Condition { field: field.into(), op: op.into(), value }
}

pub fn aggregate(src: &Source, req: &AggregateRequest) -> Result<Aggregate> {
    let op = req.value_op.clone().unwrap_or_else(|| "count".into());
    if !["count", "sum", "mean", "min", "max"].contains(&op.as_str()) {
        bail!("unknown aggregate {op} (count, sum, mean, min or max)");
    }
    if op != "count" && req.value_field.is_none() {
        bail!("choose a value field for {op}");
    }
    let only: Option<HashSet<i64>> = req.fids.as_ref().map(|v| v.iter().copied().collect());
    let mut items: Vec<(Value, Option<f64>)> = Vec::new();
    let mut total = 0u64;
    let mut nulls = 0u64;
    let mut truncated = false;
    src.scan(req.bbox, false, &mut |fid, p, _| {
        if only.as_ref().is_some_and(|s| !s.contains(&fid))
            || !req.filter.iter().all(|c| test_condition(c, p))
        {
            return Ok(true);
        }
        total += 1;
        if total > MAX_ROWS {
            truncated = true;
            return Ok(false);
        }
        let k = p.get(&req.field).cloned().unwrap_or(Value::Null);
        if k.is_null() {
            nulls += 1;
            return Ok(true);
        }
        let v = req.value_field.as_ref().and_then(|f| p.get(f)).and_then(as_num);
        items.push((k, v));
        Ok(true)
    })?;
    let total = total.min(MAX_ROWS);
    let mut other = 0u64;
    let rows: Vec<AggregateRow> = match req.r#type.as_str() {
        "bar" => {
            let mut groups: BTreeMap<String, (Value, Acc)> = BTreeMap::new();
            for (k, v) in &items {
                groups.entry(value_string(k)).or_insert_with(|| (k.clone(), Acc::default())).1.add(*v);
            }
            let mut g: Vec<(String, Value, Acc)> = groups.into_iter().map(|(s, (k, a))| (s, k, a)).collect();
            g.sort_by(|a, b| b.2.count.cmp(&a.2.count).then(a.0.cmp(&b.0)));
            let limit = req.limit.unwrap_or(20).clamp(1, 100);
            other = g.iter().skip(limit).map(|x| x.2.count).sum();
            g.into_iter()
                .take(limit)
                .map(|(s, k, a)| AggregateRow {
                    label: s.clone(),
                    key: s,
                    count: a.count,
                    value: a.value(&op),
                    conditions: vec![cond(&req.field, "eq", k)],
                })
                .collect()
        }
        "histogram" => {
            let xs: Vec<(f64, Option<f64>)> =
                items.iter().filter_map(|(k, v)| as_num(k).map(|x| (x, *v))).collect();
            if xs.is_empty() {
                vec![]
            } else {
                let lo = xs.iter().map(|x| x.0).fold(f64::INFINITY, f64::min);
                let hi = xs.iter().map(|x| x.0).fold(f64::NEG_INFINITY, f64::max);
                let n = req.bins.unwrap_or(10).clamp(2, 100);
                let w = if hi > lo { (hi - lo) / n as f64 } else { 1.0 };
                let mut accs = vec![Acc::default(); n];
                for (x, v) in &xs {
                    let i = (((x - lo) / w).floor() as usize).min(n - 1);
                    accs[i].add(*v);
                }
                accs.into_iter()
                    .enumerate()
                    .map(|(i, a)| {
                        let (b0, b1) = (
                            lo + w * i as f64,
                            if i + 1 == n { hi.max(lo + w * n as f64) } else { lo + w * (i + 1) as f64 },
                        );
                        let upper = if i + 1 == n {
                            cond(&req.field, "le", json!(b1))
                        } else {
                            cond(&req.field, "lt", json!(b1))
                        };
                        AggregateRow {
                            key: format!("{b0}"),
                            label: format!("{} – {}", super::style::fmt(b0), super::style::fmt(b1)),
                            count: a.count,
                            value: a.value(&op),
                            conditions: vec![cond(&req.field, "ge", json!(b0)), upper],
                        }
                    })
                    .collect()
            }
        }
        "line" => {
            // Ordered x: numeric when every key is a number, else by string order (dates sort).
            let numeric = items.iter().all(|(k, _)| as_num(k).is_some() && !k.is_string());
            let mut groups: Vec<(Value, Acc)> = Vec::new();
            let mut index: BTreeMap<String, usize> = BTreeMap::new();
            for (k, v) in &items {
                let key = value_string(k);
                let i = *index.entry(key).or_insert_with(|| {
                    groups.push((k.clone(), Acc::default()));
                    groups.len() - 1
                });
                groups[i].1.add(*v);
            }
            if numeric {
                groups.sort_by(|a, b| as_num(&a.0).unwrap_or(0.0).total_cmp(&as_num(&b.0).unwrap_or(0.0)));
            } else {
                groups.sort_by_key(|a| value_string(&a.0));
            }
            let limit = req.limit.unwrap_or(500).clamp(1, 2000);
            if groups.len() > limit {
                truncated = true;
                groups.truncate(limit);
            }
            groups
                .into_iter()
                .map(|(k, a)| AggregateRow {
                    key: value_string(&k),
                    label: value_string(&k),
                    count: a.count,
                    value: a.value(&op),
                    conditions: vec![cond(&req.field, "eq", k)],
                })
                .collect()
        }
        other => bail!("unknown chart type {other} (bar, line or histogram)"),
    };
    Ok(Aggregate { rows, total, nulls, other, value_op: op, value_field: req.value_field.clone(), truncated })
}

/// Properties map helper for tests.
pub fn props(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}
