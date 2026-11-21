//! Search, coordinates, routing and population (Phase 6, decision 0021).
//!
//! [`LocationService`] bundles what one installed data set offers: the regional search index,
//! the routing graph (through the routing worker) and the WorldPop product. The hosted API and
//! the desktop shell both call the same service, so search ranking, coordinate parsing, route
//! answers and population totals are identical on both.

pub mod coords;
pub mod index;
pub mod normalize;
pub mod optimize;
pub mod population;
pub mod routing;
pub mod search;

use std::{path::PathBuf, sync::Arc};

use serde::Serialize;
use serde_json::{Value, json};

use routing::{Mode, Objective, Router, RoutingGraph};
use search::{ReverseQuery, ReverseResult, SearchIndex, SearchQuery, SearchResult};

/// Typed error with a readable message and the next step. Codes follow the error contract
/// (`invalid_input`, `offline_coverage`, `missing_resource`, `missing_crs_grid`, `invalid_crs`,
/// `internal`) plus `no_road_nearby`.
#[derive(Debug, Clone, PartialEq, Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct LocationError {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default)]
    pub retryable: bool,
}

impl LocationError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), action: None, retryable: false }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_input", message)
    }
    pub fn internal(e: impl std::fmt::Display) -> Self {
        Self::new("internal", e.to_string())
    }
    pub fn action(mut self, a: impl Into<String>) -> Self {
        self.action = Some(a.into());
        self
    }
    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }
    /// Message with the suggested action appended (hosts without a separate action field).
    pub fn full_message(&self) -> String {
        match &self.action {
            Some(a) => format!("{}. {a}", self.message.trim_end_matches('.')),
            None => self.message.clone(),
        }
    }
}

/// What the installed data set offers for location work.
pub struct LocationService {
    pub dataset_id: String,
    pub dataset_version: String,
    pub region: String,
    pub search: Option<SearchIndex>,
    pub router: Option<Router>,
    pub population: Option<population::PopulationProduct>,
    /// Why a product is missing (for readable errors), by product name.
    pub missing: Vec<(String, String)>,
}

/// Resolve the search index product of a catalogue: (file, OSM revision).
pub fn search_from_catalog(
    catalog: &Value,
    file: &dyn Fn(&str) -> Option<PathBuf>,
) -> Option<(PathBuf, String)> {
    let p = catalog.get("products")?.get("search")?;
    Some((file(p["path"].as_str()?)?, p["osmRevision"].as_str().unwrap_or_default().to_string()))
}

impl LocationService {
    /// Open the products listed in a catalogue. Products that are not installed are recorded in
    /// `missing`; a product whose manifest does not match is refused (also recorded).
    pub fn from_catalog(catalog: &Value, file: &dyn Fn(&str) -> Option<PathBuf>) -> Self {
        let version = catalog["version"].as_str().unwrap_or_default().to_string();
        let region = catalog["region"]["name"].as_str().unwrap_or_default().to_string();
        let mut missing = Vec::new();
        let search = match search_from_catalog(catalog, file) {
            Some((path, rev)) => match SearchIndex::open(&path, Some(&rev), &version) {
                Ok(s) => Some(s),
                Err(e) => {
                    missing.push(("search".into(), format!("{e:#}")));
                    None
                }
            },
            None => {
                missing.push(("search".into(), "this data set has no place-search index".into()));
                None
            }
        };
        let router = match routing::graph_from_catalog(catalog, file) {
            Some(g) => match Router::open(g) {
                Ok(r) => Some(r),
                Err(e) => {
                    missing.push(("routing".into(), e.full_message()));
                    None
                }
            },
            None => {
                missing.push(("routing".into(), "this data set has no routing graph".into()));
                None
            }
        };
        let population = population::product_from_catalog(catalog, file);
        if population.is_none() {
            missing.push(("population".into(), "this data set has no population product".into()));
        }
        Self {
            dataset_id: catalog["id"].as_str().unwrap_or_default().to_string(),
            dataset_version: version,
            region,
            search,
            router,
            population,
            missing,
        }
    }

    fn unavailable(&self, product: &str, what: &str) -> LocationError {
        let why = self.missing.iter().find(|(p, _)| p == product).map(|(_, w)| w.clone()).unwrap_or_default();
        LocationError::new("offline_coverage", format!("{what} is not available on this device: {why}"))
            .action("Download a package or data set that includes it.")
    }

    pub fn index(&self) -> Result<&SearchIndex, LocationError> {
        self.search.as_ref().ok_or_else(|| self.unavailable("search", "Place search"))
    }

    pub fn router(&self) -> Result<&Router, LocationError> {
        self.router.as_ref().ok_or_else(|| self.unavailable("routing", "Routing"))
    }

    pub fn search(&self, q: &SearchQuery) -> Result<SearchResult, LocationError> {
        self.index()?.search(q)
    }

    /// Reverse lookup; with `by_route`, the nearest straight-line candidates are re-ranked by
    /// route time (fastest) or distance (shortest) for the given mode.
    pub fn reverse(
        &self,
        q: &ReverseQuery,
        by_route: Option<(Mode, Objective)>,
    ) -> Result<ReverseResult, LocationError> {
        let idx = self.index()?;
        let Some((mode, objective)) = by_route else { return idx.reverse(q) };
        const K: usize = 10;
        let mut wide = q.clone();
        wide.limit = Some(K);
        let mut res = idx.reverse(&wide)?;
        if res.nearest.is_empty() {
            return Ok(res);
        }
        let router = self.router()?;
        let targets: Vec<[f64; 2]> = res.nearest.iter().map(|n| [n.hit.lon, n.hit.lat]).collect();
        let m = router.matrix(&[[q.lon, q.lat]], &targets, mode, objective, &mut |_, _| Ok(()))?;
        let row = &m.rows[0];
        let mut ranked: Vec<(usize, Option<f64>)> = row
            .iter()
            .enumerate()
            .map(|(i, c)| {
                (
                    i,
                    match objective {
                        Objective::Fastest => c.time_s,
                        Objective::Shortest => c.distance_m,
                    },
                )
            })
            .collect();
        ranked.sort_by(|a, b| match (a.1, b.1) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.0.cmp(&b.0),
        });
        let units_factor = match q.units.as_deref().unwrap_or("m") {
            "km" => 0.001,
            "mi" => 1.0 / 1609.344,
            _ => 1.0,
        };
        let mut out = Vec::new();
        for (i, _) in ranked.into_iter().take(q.limit.unwrap_or(5).clamp(1, 50)) {
            let mut n = res.nearest[i].clone();
            let c = &row[i];
            n.hit.matched = format!("route:{}", c.status);
            if let Some(d) = c.distance_m {
                n.distance = ((d * units_factor) * 1000.0).round() / 1000.0;
            }
            n.hit.score = c.time_s.unwrap_or(f64::INFINITY).min(1e12);
            out.push((n, c.clone()));
        }
        res.nearest = out.iter().map(|(n, _)| n.clone()).collect();
        res.ranked_by = format!(
            "route ({} by {}; among the {K} nearest by straight line)",
            match objective {
                Objective::Fastest => "travel time",
                Objective::Shortest => "distance",
            },
            mode.label()
        );
        let routes: Vec<Value> = out
            .iter()
            .map(|(n, c)| json!({"id": n.hit.id, "status": c.status, "distanceM": c.distance_m, "timeS": c.time_s}))
            .collect();
        if res.message.is_none() && out.iter().all(|(_, c)| c.status != "ok") {
            res.message = Some(format!("None of the nearby results can be reached by {}.", mode.label()));
        }
        res.nearest.iter_mut().zip(routes).for_each(|(n, r)| {
            n.hit.partial = (r["status"] != "ok").then(|| format!("not reachable by {}", mode.label()));
        });
        Ok(res)
    }

    /// Capabilities and data age for the UI.
    pub fn info(&self) -> Value {
        json!({
            "datasetId": self.dataset_id,
            "datasetVersion": self.dataset_version,
            "region": self.region,
            "search": self.search.as_ref().map(|s| json!({
                "region": s.region, "bbox": s.bbox, "osmRevision": s.osm_revision, "osmTimestamp": s.osm_timestamp,
            })),
            "routing": self.router.as_ref().map(|r| json!({
                "region": r.graph.region, "bbox": r.graph.bbox, "bufferM": r.graph.buffer_m,
                "osmRevision": r.graph.osm_revision, "osmTimestamp": r.graph.osm_timestamp,
                "valhalla": r.graph.valhalla, "modes": ["car", "walk", "bike"], "objectives": ["fastest", "shortest"],
                "timeModel": "static travel time from the road data (no live traffic)",
                "limits": {"stops": routing::MAX_STOPS, "optimizeStops": optimize::MAX_STOPS, "exactOptimizeFree": optimize::EXACT_MAX_FREE,
                           "matrixSide": routing::MAX_MATRIX_SIDE, "matrixChunk": routing::CHUNK},
            })),
            "population": self.population.as_ref().map(|p| json!({
                "logicalId": p.logical_id, "product": p.product, "units": p.units, "licence": p.licence,
                "attribution": p.attribution, "resolution": p.resolution, "defaultYear": p.default_year,
                "years": p.years.iter().map(|y| json!({"year": y.year, "fields": y.fields.iter().map(|f| json!({"id": f.id, "label": f.label})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            })),
            "missing": self.missing.iter().map(|(p, w)| json!({"product": p, "reason": w})).collect::<Vec<_>>(),
        })
    }
}

/// Resources a job needs beyond its input layers, resolved by the runner from the data set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resources {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<RoutingGraph>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub population: Option<population::PopulationProduct>,
}

/// A cache of one service per data set version (hosts swap data sets when packages change).
#[derive(Default)]
pub struct ServiceCache {
    inner: std::sync::Mutex<Option<(String, Arc<LocationService>)>>,
}

impl ServiceCache {
    pub fn get(&self, key: &str, open: impl FnOnce() -> LocationService) -> Arc<LocationService> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, s)) = g.as_ref()
            && k == key
        {
            return s.clone();
        }
        let s = Arc::new(open());
        *g = Some((key.to_string(), s.clone()));
        s
    }
}
