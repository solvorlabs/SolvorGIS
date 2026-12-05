//! Renderer, label and legend rules for print (decision 0022).
//!
//! The same rules as `packages/workspace-ui/src/cartography.ts` (map), checked by both against
//! `tests/cartography/cases.json`: classes from stored breaks (a value equal to a break is in
//! the upper class), `nullColor` for missing values, categories compared as strings, first
//! matching rule wins, labels omitted when a referenced field is missing.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const NULL_COLOR: &str = "#bdbdbd";
pub const OTHER_COLOR: &str = "#9e9e9e";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    pub field: String,
    pub op: String,
    #[serde(default)]
    pub value: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleRule {
    #[serde(default)]
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub r#match: Option<String>,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    pub color: String,
    #[serde(default)]
    pub outline_color: Option<String>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub radius: Option<f64>,
    #[serde(default)]
    pub min_zoom: Option<f64>,
    #[serde(default)]
    pub max_zoom: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub value: Value,
    #[serde(default)]
    pub label: Option<String>,
    pub color: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Renderer {
    pub r#type: String,
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default)]
    pub normalize_by: Option<String>,
    #[serde(default)]
    pub breaks: Vec<f64>,
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default)]
    pub ramp: Option<String>,
    #[serde(default)]
    pub categories: Vec<Category>,
    #[serde(default)]
    pub other_color: Option<String>,
    #[serde(default)]
    pub null_color: Option<String>,
    #[serde(default)]
    pub show_other: Option<bool>,
    #[serde(default)]
    pub rules: Vec<StyleRule>,
    #[serde(default)]
    pub else_color: Option<String>,
    #[serde(default)]
    pub weight_field: Option<String>,
    #[serde(default)]
    pub radius_px: Option<f64>,
    #[serde(default)]
    pub intensity: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelStyle {
    pub expression: String,
    #[serde(default)]
    pub min_zoom: Option<f64>,
    #[serde(default)]
    pub max_zoom: Option<f64>,
    #[serde(default)]
    pub size_pt: Option<f64>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub halo_color: Option<String>,
    #[serde(default)]
    pub placement: Option<String>,
    #[serde(default)]
    pub allow_overlap: Option<bool>,
}

/// A layer's display settings (project `LayerStyle`); unknown keys are ignored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerStyle {
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub outline_color: Option<String>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub radius: Option<f64>,
    #[serde(default)]
    pub labels: Option<bool>,
    #[serde(default)]
    pub renderer: Option<Renderer>,
    #[serde(default)]
    pub label: Option<LabelStyle>,
    #[serde(default)]
    pub bands: Option<Vec<usize>>,
    #[serde(default)]
    pub stretch: Option<Vec<[f64; 2]>>,
    #[serde(default)]
    pub colormap: Option<String>,
}

fn missing(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::Number(n)) => !n.as_f64().is_some_and(f64::is_finite),
        _ => false,
    }
}

/// String form used for category matching (same as JavaScript `String(v)`).
pub fn value_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            Some(f) => format!("{f}"),
            None => n.to_string(),
        },
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

fn num(v: Option<&Value>) -> Option<f64> {
    if missing(v) {
        return None;
    }
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(*b as i64 as f64),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

pub fn test_condition(c: &Condition, p: &Map<String, Value>) -> bool {
    let v = p.get(&c.field);
    match c.op.as_str() {
        "isNull" => missing(v),
        "notNull" => !missing(v),
        "in" => {
            !missing(v)
                && c.value.as_array().is_some_and(|a| {
                    let s = value_string(v.unwrap_or(&Value::Null));
                    a.iter().any(|x| value_string(x) == s)
                })
        }
        op => {
            if missing(v) {
                return false;
            }
            if let Some(want) = c.value.as_f64().filter(|_| c.value.is_number()) {
                let Some(n) = num(v) else { return false };
                return match op {
                    "eq" => n == want,
                    "ne" => n != want,
                    "lt" => n < want,
                    "le" => n <= want,
                    "gt" => n > want,
                    _ => n >= want,
                };
            }
            let a = value_string(v.unwrap_or(&Value::Null));
            let b = value_string(&c.value);
            match op {
                "eq" => a == b,
                "ne" => a != b,
                "lt" => a < b,
                "le" => a <= b,
                "gt" => a > b,
                _ => a >= b,
            }
        }
    }
}

pub fn rule_matches(r: &StyleRule, p: &Map<String, Value>) -> bool {
    if r.conditions.is_empty() {
        return true;
    }
    if r.r#match.as_deref() == Some("any") {
        r.conditions.iter().any(|c| test_condition(c, p))
    } else {
        r.conditions.iter().all(|c| test_condition(c, p))
    }
}

pub fn class_index(x: f64, breaks: &[f64]) -> usize {
    breaks.iter().take_while(|b| x >= **b).count()
}

/// Colour of a feature (None = not drawn) at a map zoom (rules with a scale range).
pub fn feature_color(
    r: Option<&Renderer>,
    p: &Map<String, Value>,
    fallback: &str,
    zoom: Option<f64>,
) -> Option<String> {
    let Some(r) = r else { return Some(fallback.into()) };
    let null = r.null_color.clone().unwrap_or_else(|| NULL_COLOR.into());
    match r.r#type.as_str() {
        "categorized" => {
            let v = p.get(r.field.as_deref().unwrap_or(""));
            if missing(v) {
                return Some(null);
            }
            let s = value_string(v.unwrap_or(&Value::Null));
            if let Some(c) = r.categories.iter().find(|c| value_string(&c.value) == s) {
                return Some(c.color.clone());
            }
            if r.show_other == Some(false) {
                None
            } else {
                Some(r.other_color.clone().unwrap_or_else(|| OTHER_COLOR.into()))
            }
        }
        "graduated" | "choropleth" => {
            let mut x = num(p.get(r.field.as_deref().unwrap_or("")));
            if r.r#type == "choropleth"
                && let Some(n) = &r.normalize_by
            {
                x = match (x, num(p.get(n))) {
                    (Some(a), Some(d)) if d != 0.0 => Some(a / d),
                    _ => None,
                };
            }
            let Some(x) = x else { return Some(null) };
            let i = class_index(x, &r.breaks).min(r.colors.len().saturating_sub(1));
            Some(r.colors.get(i).cloned().unwrap_or_else(|| fallback.into()))
        }
        "rules" => {
            for rule in &r.rules {
                if let Some(z) = zoom
                    && (rule.min_zoom.is_some_and(|m| z < m) || rule.max_zoom.is_some_and(|m| z >= m))
                {
                    continue;
                }
                if rule_matches(rule, p) {
                    return Some(rule.color.clone());
                }
            }
            r.else_color.clone()
        }
        _ => Some(fallback.into()),
    }
}

/// The rule that colours a feature (for its outline and width).
pub fn matching_rule<'a>(
    r: &'a Renderer,
    p: &Map<String, Value>,
    zoom: Option<f64>,
) -> Option<&'a StyleRule> {
    r.rules.iter().find(|rule| {
        let in_range = zoom
            .is_none_or(|z| !(rule.min_zoom.is_some_and(|m| z < m) || rule.max_zoom.is_some_and(|m| z >= m)));
        in_range && rule_matches(rule, p)
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    Field(String),
}

pub fn parse_template(t: &str) -> Vec<Part> {
    let cs: Vec<char> = t.chars().collect();
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c == '{' && cs.get(i + 1) == Some(&'{') {
            buf.push('{');
            i += 2;
            continue;
        }
        if c == '}' && cs.get(i + 1) == Some(&'}') {
            buf.push('}');
            i += 2;
            continue;
        }
        if c == '{' {
            match cs[i + 1..].iter().position(|x| *x == '}') {
                Some(j) => {
                    if !buf.is_empty() {
                        out.push(Part::Text(std::mem::take(&mut buf)));
                    }
                    out.push(Part::Field(cs[i + 1..i + 1 + j].iter().collect::<String>().trim().to_string()));
                    i += j + 2;
                    continue;
                }
                None => {
                    buf.extend(&cs[i..]);
                    break;
                }
            }
        }
        buf.push(c);
        i += 1;
    }
    if !buf.is_empty() {
        out.push(Part::Text(buf));
    }
    out
}

fn label_value(v: &Value) -> String {
    match v {
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0);
            if f.fract() == 0.0 {
                format!("{}", f as i64)
            } else {
                value_string(&Value::from((f * 1000.0).round() / 1000.0))
            }
        }
        other => value_string(other),
    }
}

/// Label text, or None when a referenced field is missing or the text is empty.
pub fn label_text(template: &str, p: &Map<String, Value>) -> Option<String> {
    label_from_parts(&parse_template(template), p)
}

pub(crate) fn label_from_parts(parts: &[Part], p: &Map<String, Value>) -> Option<String> {
    let mut s = String::new();
    for part in parts {
        match part {
            Part::Text(t) => s.push_str(t),
            Part::Field(f) => {
                let v = p.get(f);
                if missing(v) || v.is_some_and(|x| x.as_str() == Some("")) {
                    return None;
                }
                s.push_str(&label_value(v.unwrap_or(&Value::Null)));
            }
        }
    }
    let t = s.trim().to_string();
    (!t.is_empty()).then_some(t)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegendEntry {
    pub label: String,
    pub color: String,
    /// fill | line | point | ramp
    pub swatch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ramp: Vec<String>,
}

/// Number for legends: ≤ 3 decimals by magnitude, thousands separators.
pub fn fmt(x: f64) -> String {
    let a = x.abs();
    let d: i32 = if a >= 100.0 {
        0
    } else if a >= 1.0 {
        2
    } else {
        3
    };
    let r = (x * 10f64.powi(d)).round() / 10f64.powi(d);
    let mut s = format!("{:.*}", d as usize, r);
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    let (sign, rest) = if let Some(r) = s.strip_prefix('-') { ("-", r.to_string()) } else { ("", s) };
    let (int, frac) = match rest.split_once('.') {
        Some((i, f)) => (i.to_string(), format!(".{f}")),
        None => (rest, String::new()),
    };
    let mut grouped = String::new();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    format!("{sign}{grouped}{frac}")
}

pub fn class_labels(breaks: &[f64]) -> Vec<String> {
    if breaks.is_empty() {
        return vec!["All values".into()];
    }
    let mut out = vec![format!("< {}", fmt(breaks[0]))];
    for w in breaks.windows(2) {
        out.push(format!("{} – < {}", fmt(w[0]), fmt(w[1])));
    }
    out.push(format!("≥ {}", fmt(breaks[breaks.len() - 1])));
    out
}

pub fn swatch_for(geometry: &str) -> &'static str {
    let g = geometry.to_ascii_lowercase();
    if g.contains("polygon") {
        "fill"
    } else if g.contains("line") {
        "line"
    } else {
        "point"
    }
}

const RAMPS: &[(&str, &[&str])] = &[
    ("blues", &["#eff3ff", "#c6dbef", "#9ecae1", "#6baed6", "#4292c6", "#2171b5", "#084594"]),
    ("greens", &["#edf8e9", "#c7e9c0", "#a1d99b", "#74c476", "#41ab5d", "#238b45", "#005a32"]),
    ("oranges", &["#feedde", "#fdd0a2", "#fdae6b", "#fd8d3c", "#f16913", "#d94801", "#8c2d04"]),
    ("purples", &["#f2f0f7", "#dadaeb", "#bcbddc", "#9e9ac8", "#807dba", "#6a51a3", "#4a1486"]),
    ("reds", &["#fee5d9", "#fcbba1", "#fc9272", "#fb6a4a", "#ef3b2c", "#cb181d", "#99000d"]),
    ("viridis", &["#440154", "#443983", "#31688e", "#21918c", "#35b779", "#90d743", "#fde725"]),
    ("magma", &["#000004", "#2c115f", "#721f81", "#b73779", "#f1605d", "#feb078", "#fcfdbf"]),
];

pub fn hex_rgb(h: &str) -> [f64; 3] {
    let p = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0) as f64 / 255.0;
    [p(1), p(3), p(5)]
}

/// k colours along a named ramp (same as the map's `rampColors`).
pub fn ramp_colors(name: &str, k: usize) -> Vec<String> {
    let stops = RAMPS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s).unwrap_or(RAMPS[0].1);
    if k <= 1 {
        return vec![stops[stops.len() - 1].to_string()];
    }
    (0..k)
        .map(|i| {
            let t = i as f64 / (k - 1) as f64 * (stops.len() - 1) as f64;
            let a = t.floor() as usize;
            let b = (a + 1).min(stops.len() - 1);
            let (ca, cb) = (hex_rgb(stops[a]), hex_rgb(stops[b]));
            let c: Vec<u8> = (0..3)
                .map(|j| ((ca[j] + (cb[j] - ca[j]) * (t - a as f64)) * 255.0).round().clamp(0.0, 255.0) as u8)
                .collect();
            format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
        })
        .collect()
}

pub fn legend_entries(
    r: Option<&Renderer>,
    layer_name: &str,
    geometry: &str,
    fallback: &str,
) -> Vec<LegendEntry> {
    let sw = swatch_for(geometry).to_string();
    let e = |label: String, color: String| LegendEntry {
        label,
        color,
        swatch: sw.clone(),
        outline: None,
        ramp: vec![],
    };
    let Some(r) = r else { return vec![e(layer_name.into(), fallback.into())] };
    let null = r.null_color.clone().unwrap_or_else(|| NULL_COLOR.into());
    let mut out = Vec::new();
    match r.r#type.as_str() {
        "categorized" => {
            for c in &r.categories {
                out.push(e(c.label.clone().unwrap_or_else(|| value_string(&c.value)), c.color.clone()));
            }
            if r.show_other != Some(false) {
                out.push(e("Other".into(), r.other_color.clone().unwrap_or_else(|| OTHER_COLOR.into())));
            }
        }
        "graduated" | "choropleth" => {
            for (i, l) in class_labels(&r.breaks).into_iter().enumerate() {
                let c = r
                    .colors
                    .get(i.min(r.colors.len().saturating_sub(1)))
                    .cloned()
                    .unwrap_or_else(|| fallback.into());
                out.push(e(l, c));
            }
        }
        "rules" => {
            for rule in &r.rules {
                out.push(LegendEntry {
                    label: rule.label.clone(),
                    color: rule.color.clone(),
                    swatch: sw.clone(),
                    outline: rule.outline_color.clone(),
                    ramp: vec![],
                });
            }
            if let Some(c) = &r.else_color {
                out.push(e("Other".into(), c.clone()));
            }
            return out;
        }
        "heatmap" => {
            let ramp = ramp_colors(r.ramp.as_deref().unwrap_or("magma"), 5);
            let what = r.weight_field.as_ref().map(|w| format!("({w})")).unwrap_or_else(|| "points".into());
            return vec![LegendEntry {
                label: format!("Fewer → more {what}"),
                color: ramp[4].clone(),
                swatch: "ramp".into(),
                outline: None,
                ramp,
            }];
        }
        _ => return vec![e(layer_name.into(), fallback.into())],
    }
    out.push(e("No data".into(), null));
    out
}

const EARTH: f64 = 40_075_016.686;
const M_PER_CSS_PX: f64 = 0.0254 / 96.0;

pub fn scale_for_zoom(zoom: f64, lat: f64) -> f64 {
    EARTH * lat.to_radians().cos() / (512.0 * 2f64.powf(zoom) * M_PER_CSS_PX)
}

pub fn zoom_for_scale(scale: f64, lat: f64) -> f64 {
    (EARTH * lat.to_radians().cos() / (512.0 * scale * M_PER_CSS_PX)).log2()
}
