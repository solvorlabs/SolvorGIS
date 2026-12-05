//! Routing on a packaged Valhalla graph through the routing worker (decision 0004, 0021).
//!
//! The worker (`workers/routing`) links Valhalla's library and speaks JSON lines over stdio. This
//! module owns one worker process per graph, checks coverage before asking it anything, and
//! turns its answers into typed results:
//!
//! * **Routes** are computed leg by leg, so one impossible leg (an island, a one-way trap, a
//!   mode that may not use a road) is reported as *unreachable* while the other legs still show.
//! * **Objectives**: `fastest` minimises static travel time (Valhalla's speeds, no live
//!   traffic; route-preference penalties neutral, legal access penalties kept, see
//!   [`Router::costing_options`]); `shortest` sets the costing's `shortest` flag, which minimises
//!   distance (checked against the routing oracle).
//! * **Modes**: car = `auto`, walk = `pedestrian`, bike = `bicycle`; one-way rules, access tags
//!   and mapped turn restrictions come from the graph.
//! * **Matrices** use exact one-to-many Dijkstra (`timedistancematrix`), chunked to at most
//!   [`CHUNK`] × [`CHUNK`] locations per call; input order is preserved and unreachable cells are
//!   serialized with `status = "unreachable"` and no numbers.
//! * **Service areas** come from edge expansion with exact per-edge durations and distances;
//!   **isochrone polygons** are Valhalla's grid contours and are labelled approximations.
//! * **Coverage**: a location outside the graph's bounds fails with `offline_coverage` naming
//!   the region; a location with no road within reach fails with `no_road_nearby`.

use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Mutex, mpsc},
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{LocationError, search::geodesic_m};

/// A reached edge: coordinates, duration (s) and distance (m) at its far end.
pub type Edge = (Vec<[f64; 2]>, f64, f64);

/// Locations per side of one matrix call.
pub const CHUNK: usize = 50;
/// Locations per side of one matrix job.
pub const MAX_MATRIX_SIDE: usize = 250;
/// Stops in one route request.
pub const MAX_STOPS: usize = 50;
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// A routing graph on this device, resolved from the catalogue's `routing` product.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingGraph {
    /// Valhalla tile extract (tar).
    pub tar: PathBuf,
    /// Valhalla configuration template written by the graph build.
    pub config: PathBuf,
    /// Coverage [w, s, e, n] (the region plus its boundary buffer).
    pub bbox: [f64; 4],
    pub region: String,
    pub buffer_m: f64,
    pub osm_revision: String,
    pub osm_timestamp: String,
    pub valhalla: String,
    pub dataset_version: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Car,
    Walk,
    Bike,
}

impl Mode {
    pub fn costing(self) -> &'static str {
        match self {
            Mode::Car => "auto",
            Mode::Walk => "pedestrian",
            Mode::Bike => "bicycle",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Mode::Car => "car",
            Mode::Walk => "walking",
            Mode::Bike => "cycling",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Objective {
    #[default]
    Fastest,
    Shortest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stop {
    pub lon: f64,
    pub lat: f64,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteRequest {
    pub stops: Vec<Stop>,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub objective: Objective,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizeRequest {
    pub stops: Vec<Stop>,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub objective: Objective,
    #[serde(default = "yes")]
    pub keep_first: bool,
    #[serde(default = "yes")]
    pub keep_last: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Leg {
    pub from: usize,
    pub to: usize,
    pub reachable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<f64>,
    pub shape: Vec<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataAge {
    pub source: &'static str,
    pub osm_revision: String,
    pub osm_timestamp: String,
    pub graph_version: String,
    pub valhalla: String,
    pub region: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteResult {
    pub mode: Mode,
    pub objective: Objective,
    pub costing: &'static str,
    pub time_model: &'static str,
    pub legs: Vec<Leg>,
    pub reachable: bool,
    pub distance_m: f64,
    pub time_s: f64,
    pub minutes: f64,
    pub unreachable_legs: usize,
    pub data: DataAge,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizeResult {
    pub order: Vec<usize>,
    pub method: &'static str,
    pub method_note: String,
    pub metric: &'static str,
    pub cost_before: f64,
    pub cost_after: f64,
    pub improved: bool,
    pub route: RouteResult,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    /// ok | unreachable | out_of_coverage | no_road_nearby
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Matrix {
    pub rows: Vec<Vec<Cell>>,
    pub chunks: usize,
    pub algorithm: &'static str,
}

/// Locate the routing worker: `SOLVOR_ROUTING_WORKER`, next to the running executable (or in
/// its `routing/` folder), or the repository build under `workers/routing/dist/<target>/bin`.
/// A verified routing worker from an installed tool pack (set by the desktop host); preferred
/// over the one bundled with the app, so a tool pack can update or repair it offline.
static INSTALLED_WORKER: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

pub fn use_installed_worker(p: Option<PathBuf>) {
    *INSTALLED_WORKER.write().unwrap_or_else(std::sync::PoisonError::into_inner) = p;
}

pub fn worker_exe() -> Option<PathBuf> {
    let name = if cfg!(windows) { "solvor-routing-worker.exe" } else { "solvor-routing-worker" };
    if let Some(p) = std::env::var_os("SOLVOR_ROUTING_WORKER").map(PathBuf::from)
        && p.is_file()
    {
        return Some(p);
    }
    if let Some(p) = INSTALLED_WORKER.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
        && p.is_file()
    {
        return Some(p);
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    for c in [dir.join(name), dir.join("routing").join(name), dir.join("routing").join("bin").join(name)] {
        if c.is_file() {
            return Some(c);
        }
    }
    // Linux packages (.deb, AppImage): usr/bin/<app> with the worker in the resource folder
    // usr/lib/Solvor GIS/routing/bin (its libraries in routing/lib).
    #[cfg(target_os = "linux")]
    {
        let c = dir.join("../lib/Solvor GIS/routing/bin").join(name);
        if c.is_file() {
            return Some(c);
        }
    }
    let triple = if cfg!(windows) {
        "x86_64-pc-windows-msvc"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") { "aarch64-apple-darwin" } else { "x86_64-apple-darwin" }
    } else {
        "x86_64-unknown-linux-gnu"
    };
    let mut d = Some(dir);
    while let Some(x) = d {
        let c = x.join("workers").join("routing").join("dist").join(triple).join("bin").join(name);
        if c.is_file() {
            return Some(c);
        }
        d = x.parent();
    }
    None
}

struct Proc {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    n: u64,
    config: PathBuf,
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.config);
    }
}

/// One worker process for one graph; calls are serialized.
pub struct Router {
    pub graph: RoutingGraph,
    exe: PathBuf,
    proc: Mutex<Option<Proc>>,
}

fn worker_config(g: &RoutingGraph) -> Result<PathBuf> {
    let text = std::fs::read_to_string(&g.config).with_context(|| format!("read {}", g.config.display()))?;
    let mut cfg: Value = serde_json::from_str(&text)?;
    let m = cfg
        .get_mut("mjolnir")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| anyhow!("routing config has no mjolnir section"))?;
    m.insert("tile_extract".into(), json!(g.tar.to_string_lossy()));
    m.insert("tile_dir".into(), json!(g.tar.with_extension("tiles-not-used").to_string_lossy()));
    m.insert("admin".into(), json!(""));
    m.insert("timezone".into(), json!(""));
    m.remove("traffic_extract");
    let dir = std::env::temp_dir().join("solvor-routing");
    std::fs::create_dir_all(&dir)?;
    // One file per worker start, written whole before the worker reads it: two routers starting
    // at once in one process (tests, hosted requests) must never share a half-written config.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stem = format!("worker-{}-{}-{n}", g.sha256.get(..12).unwrap_or("graph"), std::process::id());
    let path = dir.join(format!("{stem}.json"));
    let tmp = dir.join(format!("{stem}.json.tmp"));
    std::fs::write(&tmp, serde_json::to_vec(&cfg)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

fn decode_polyline6(s: &str) -> Vec<[f64; 2]> {
    let b = s.as_bytes();
    let (mut i, mut lat, mut lon) = (0usize, 0i64, 0i64);
    let mut out = Vec::new();
    while i < b.len() {
        let mut vals = [0i64; 2];
        for v in vals.iter_mut() {
            let (mut shift, mut result) = (0, 0i64);
            loop {
                if i >= b.len() {
                    return out;
                }
                let c = b[i] as i64 - 63;
                i += 1;
                result |= (c & 0x1f) << shift;
                shift += 5;
                if c < 0x20 {
                    break;
                }
            }
            *v = if result & 1 != 0 { !(result >> 1) } else { result >> 1 };
        }
        lat += vals[0];
        lon += vals[1];
        out.push([lon as f64 / 1e6, lat as f64 / 1e6]);
    }
    out
}

impl Router {
    pub fn new(graph: RoutingGraph, exe: PathBuf) -> Self {
        Self { graph, exe, proc: Mutex::new(None) }
    }

    /// Open with the worker found by [`worker_exe`].
    pub fn open(graph: RoutingGraph) -> Result<Self, LocationError> {
        let exe = worker_exe().ok_or_else(|| {
            LocationError::new("missing_resource", "the routing worker is not installed on this device")
                .action("Reinstall Solvor GIS or set SOLVOR_ROUTING_WORKER to the routing worker executable.")
        })?;
        if !graph.tar.is_file() {
            return Err(LocationError::new(
                "offline_coverage",
                "the routing graph is not available on this device",
            )
            .action("Download a package or data set that includes the routing graph."));
        }
        Ok(Self::new(graph, exe))
    }

    fn spawn(&self) -> Result<Proc> {
        let config = worker_config(&self.graph)?;
        let mut child = Command::new(&self.exe)
            .arg(&config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("start {}", self.exe.display()))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("no worker stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("no worker stdout"))?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(l) = line else { break };
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        let ready = rx.recv_timeout(Duration::from_secs(60)).context("the routing worker did not start")?;
        let v: Value = serde_json::from_str(&ready)?;
        if v["ok"] != json!(true) {
            return Err(anyhow!("the routing worker failed to load the graph: {ready}"));
        }
        Ok(Proc { child, stdin, lines: rx, n: 0, config })
    }

    /// Send one action; `Ok(Err(..))` carries a Valhalla error (code, message).
    fn call(
        &self,
        action: &str,
        request: Value,
    ) -> Result<std::result::Result<Value, (String, String)>, LocationError> {
        let mut guard = self.proc.lock().unwrap_or_else(|e| e.into_inner());
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(self.spawn().map_err(LocationError::internal)?);
            }
            let p = guard.as_mut().expect("spawned");
            p.n += 1;
            let id = p.n.to_string();
            let mut line = serde_json::to_vec(&json!({"id": id, "action": action, "request": request}))
                .map_err(LocationError::internal)?;
            line.push(b'\n');
            let sent = p.stdin.write_all(&line).and_then(|_| p.stdin.flush());
            if sent.is_err() {
                *guard = None; // worker died: restart once
                continue;
            }
            match p.lines.recv_timeout(CALL_TIMEOUT) {
                Ok(resp) => {
                    let mut v: Value = serde_json::from_str(&resp).map_err(LocationError::internal)?;
                    if v["ok"] == json!(true) {
                        return Ok(Ok(v.get_mut("result").map(Value::take).unwrap_or(Value::Null)));
                    }
                    let code = v["error"]["code"].as_str().unwrap_or("internal").to_string();
                    let msg = v["error"]["message"].as_str().unwrap_or("").to_string();
                    return Ok(Err((code, msg)));
                }
                Err(_) if attempt == 0 => {
                    *guard = None;
                    continue;
                }
                Err(_) => break,
            }
        }
        *guard = None;
        Err(LocationError::new("internal", "the routing worker stopped responding").retryable())
    }

    pub fn data_age(&self) -> DataAge {
        DataAge {
            source: "OpenStreetMap",
            osm_revision: self.graph.osm_revision.clone(),
            osm_timestamp: self.graph.osm_timestamp.clone(),
            graph_version: self.graph.dataset_version.clone(),
            valhalla: self.graph.valhalla.clone(),
            region: self.graph.region.clone(),
        }
    }

    pub fn covers(&self, lon: f64, lat: f64) -> bool {
        let b = self.graph.bbox;
        lon >= b[0] && lon <= b[2] && lat >= b[1] && lat <= b[3]
    }

    fn coverage_error(&self, what: &str) -> LocationError {
        LocationError::new(
            "offline_coverage",
            format!(
                "{what} is outside the routing graph ({}, including a {:.0} km boundary buffer)",
                self.graph.region,
                self.graph.buffer_m / 1000.0
            ),
        )
        .action("Choose a point inside the covered area, or download a package or data set whose routing graph covers it.")
    }

    fn check_stops(&self, stops: &[Stop]) -> Result<(), LocationError> {
        if stops.len() < 2 {
            return Err(LocationError::invalid("give at least two stops"));
        }
        if stops.len() > MAX_STOPS {
            return Err(LocationError::invalid(format!(
                "a route can have at most {MAX_STOPS} stops ({} given)",
                stops.len()
            )));
        }
        for (i, s) in stops.iter().enumerate() {
            if !s.lon.is_finite() || !s.lat.is_finite() {
                return Err(LocationError::invalid(format!("stop {} has no valid coordinates", i + 1)));
            }
            if !self.covers(s.lon, s.lat) {
                return Err(self.coverage_error(&format!(
                    "Stop {} ({})",
                    i + 1,
                    s.name.clone().unwrap_or_else(|| format!("{:.5}, {:.5}", s.lat, s.lon))
                )));
            }
        }
        Ok(())
    }

    /// Costing options for an objective.
    ///
    /// `fastest` is the **static travel-time** objective: Valhalla's route-preference penalties
    /// (per-maneuver penalty, gate cost, service-road penalty and factor, living-street
    /// avoidance) are set neutral, so the cost is the travel time. Penalties for legal access
    /// limits (destination-only, private access) keep their defaults. With stock preferences the
    /// "fastest" route could take longer than the shortest one (2 of 4 Delft gate pairs).
    pub fn costing_options(mode: Mode, objective: Objective) -> Value {
        match (objective, mode) {
            (Objective::Shortest, _) => json!({ mode.costing(): {"shortest": true} }),
            (Objective::Fastest, Mode::Car) => json!({"auto": {
                "maneuver_penalty": 0, "gate_cost": 0, "service_penalty": 0, "service_factor": 1, "use_living_streets": 0.5
            }}),
            (Objective::Fastest, _) => json!({ mode.costing(): {"maneuver_penalty": 0} }),
        }
    }

    /// Indices of locations with no usable road nearby for this mode.
    pub fn unsnappable(&self, pts: &[[f64; 2]], mode: Mode) -> Result<Vec<bool>, LocationError> {
        let mut out = Vec::with_capacity(pts.len());
        for chunk in pts.chunks(100) {
            let locs: Vec<Value> = chunk.iter().map(|p| json!({"lon": p[0], "lat": p[1]})).collect();
            let r =
                self.call("locate", json!({"locations": locs, "costing": mode.costing(), "verbose": false}))?;
            let arr = match r {
                Ok(Value::Array(a)) => a,
                Ok(_) => vec![],
                Err((c, m)) => {
                    return Err(LocationError::new("internal", format!("locate failed ({c}): {m}")));
                }
            };
            for (k, _) in chunk.iter().enumerate() {
                let edges = arr.get(k).and_then(|x| x["edges"].as_array()).map_or(0, Vec::len);
                out.push(edges == 0);
            }
        }
        Ok(out)
    }

    fn leg(
        &self,
        a: &Stop,
        b: &Stop,
        from: usize,
        mode: Mode,
        objective: Objective,
    ) -> Result<Leg, LocationError> {
        let req = json!({
            "locations": [{"lon": a.lon, "lat": a.lat}, {"lon": b.lon, "lat": b.lat}],
            "costing": mode.costing(),
            "costing_options": Self::costing_options(mode, objective),
            "units": "kilometers",
            "directions_options": {"narrative": false},
        });
        match self.call("route", req)? {
            Ok(r) => {
                let l = &r["trip"]["legs"][0];
                let dist = l["summary"]["length"].as_f64().unwrap_or(0.0) * 1000.0;
                let time = l["summary"]["time"].as_f64().unwrap_or(0.0);
                Ok(Leg {
                    from,
                    to: from + 1,
                    reachable: true,
                    distance_m: Some((dist * 10.0).round() / 10.0),
                    time_s: Some((time * 10.0).round() / 10.0),
                    minutes: Some((time / 6.0).round() / 10.0),
                    shape: decode_polyline6(l["shape"].as_str().unwrap_or("")),
                    reason: None,
                })
            }
            Err((code, msg)) => {
                let reason = match code.as_str() {
                    "valhalla_442" | "valhalla_443" => format!(
                        "no {} route connects stop {} to stop {} (one-way streets, access rules or turn restrictions block every path)",
                        mode.label(),
                        from + 1,
                        from + 2
                    ),
                    "valhalla_171" => format!(
                        "stop {} or {} is not near a road usable by {}",
                        from + 1,
                        from + 2,
                        mode.label()
                    ),
                    "valhalla_154" | "valhalla_155" => format!(
                        "the leg from stop {} to {} is longer than the routing limit for {}",
                        from + 1,
                        from + 2,
                        mode.label()
                    ),
                    _ => format!("leg {} → {} could not be routed: {msg}", from + 1, from + 2),
                };
                Ok(Leg {
                    from,
                    to: from + 1,
                    reachable: false,
                    distance_m: None,
                    time_s: None,
                    minutes: None,
                    shape: vec![],
                    reason: Some(reason),
                })
            }
        }
    }

    pub fn route(&self, r: &RouteRequest) -> Result<RouteResult, LocationError> {
        self.check_stops(&r.stops)?;
        let mut legs = Vec::with_capacity(r.stops.len() - 1);
        for (i, w) in r.stops.windows(2).enumerate() {
            legs.push(self.leg(&w[0], &w[1], i, r.mode, r.objective)?);
        }
        Ok(self.assemble(legs, r.mode, r.objective))
    }

    fn assemble(&self, legs: Vec<Leg>, mode: Mode, objective: Objective) -> RouteResult {
        let unreachable = legs.iter().filter(|l| !l.reachable).count();
        let distance: f64 = legs.iter().filter_map(|l| l.distance_m).sum();
        let time: f64 = legs.iter().filter_map(|l| l.time_s).sum();
        let mut warnings = Vec::new();
        if unreachable > 0 {
            warnings.push(format!(
                "{unreachable} of {} legs cannot be travelled by {}; totals cover the reachable legs only.",
                legs.len(),
                mode.label()
            ));
        }
        RouteResult {
            mode,
            objective,
            costing: mode.costing(),
            time_model: "static travel time from the road data (no live traffic; route-preference penalties neutral)",
            reachable: unreachable == 0,
            distance_m: (distance * 10.0).round() / 10.0,
            time_s: (time * 10.0).round() / 10.0,
            minutes: (time / 6.0).round() / 10.0,
            unreachable_legs: unreachable,
            legs,
            data: self.data_age(),
            warnings,
        }
    }

    /// Exact matrix, chunked; `progress(done_chunks, total_chunks)` may cancel by returning Err.
    pub fn matrix(
        &self,
        sources: &[[f64; 2]],
        targets: &[[f64; 2]],
        mode: Mode,
        objective: Objective,
        progress: &mut dyn FnMut(usize, usize) -> Result<(), LocationError>,
    ) -> Result<Matrix, LocationError> {
        if sources.is_empty() || targets.is_empty() {
            return Err(LocationError::invalid("give at least one origin and one destination"));
        }
        if sources.len() > MAX_MATRIX_SIDE || targets.len() > MAX_MATRIX_SIDE {
            return Err(LocationError::invalid(format!(
                "a matrix job takes at most {MAX_MATRIX_SIDE} origins and {MAX_MATRIX_SIDE} destinations ({} × {} given)",
                sources.len(),
                targets.len()
            ))
            .action("Split the points into several jobs."));
        }
        let cover_s: Vec<bool> = sources.iter().map(|p| self.covers(p[0], p[1])).collect();
        let cover_t: Vec<bool> = targets.iter().map(|p| self.covers(p[0], p[1])).collect();
        let in_s: Vec<[f64; 2]> =
            sources.iter().zip(&cover_s).filter(|(_, c)| **c).map(|(p, _)| *p).collect();
        let in_t: Vec<[f64; 2]> =
            targets.iter().zip(&cover_t).filter(|(_, c)| **c).map(|(p, _)| *p).collect();
        let snap_s = self.unsnappable(&in_s, mode)?;
        let snap_t = (in_t != in_s).then(|| self.unsnappable(&in_t, mode)).transpose()?;
        // Status of every source/target, and the routable subset with its original index.
        let status = |cover: &[bool], snap: &[bool]| -> Vec<&'static str> {
            let mut k = 0;
            cover
                .iter()
                .map(|c| {
                    if !*c {
                        "out_of_coverage"
                    } else {
                        let s = snap[k];
                        k += 1;
                        if s { "no_road_nearby" } else { "ok" }
                    }
                })
                .collect()
        };
        let st_s = status(&cover_s, &snap_s);
        let st_t = status(&cover_t, snap_t.as_deref().unwrap_or(&snap_s));
        let rs: Vec<usize> = (0..sources.len()).filter(|i| st_s[*i] == "ok").collect();
        let rt: Vec<usize> = (0..targets.len()).filter(|i| st_t[*i] == "ok").collect();
        let mut rows: Vec<Vec<Cell>> = (0..sources.len())
            .map(|i| {
                (0..targets.len())
                    .map(|j| {
                        let s = if st_s[i] != "ok" { st_s[i] } else { st_t[j] };
                        Cell {
                            status: if s == "ok" { "unreachable" } else { s },
                            distance_m: None,
                            time_s: None,
                        }
                    })
                    .collect()
            })
            .collect();
        let total = rs.len().div_ceil(CHUNK) * rt.len().div_ceil(CHUNK);
        let mut done = 0;
        progress(done, total)?;
        for sc in rs.chunks(CHUNK) {
            for tc in rt.chunks(CHUNK) {
                let req = json!({
                    "sources": sc.iter().map(|i| json!({"lon": sources[*i][0], "lat": sources[*i][1]})).collect::<Vec<_>>(),
                    "targets": tc.iter().map(|j| json!({"lon": targets[*j][0], "lat": targets[*j][1]})).collect::<Vec<_>>(),
                    "costing": mode.costing(),
                    "costing_options": Self::costing_options(mode, objective),
                    "units": "kilometers",
                });
                let res = match self.call("matrix", req)? {
                    Ok(v) => v,
                    Err((c, m)) => {
                        return Err(
                            LocationError::new("internal", format!("matrix failed ({c}): {m}")).retryable()
                        );
                    }
                };
                for (a, row) in res["sources_to_targets"].as_array().into_iter().flatten().enumerate() {
                    for (b, c) in row.as_array().into_iter().flatten().enumerate() {
                        let (Some(&si), Some(&ti)) = (sc.get(a), tc.get(b)) else { continue };
                        let d = c["distance"].as_f64();
                        let t = c["time"].as_f64();
                        rows[si][ti] = match (d, t) {
                            (Some(d), Some(t)) => Cell {
                                status: "ok",
                                distance_m: Some((d * 10_000.0).round() / 10.0),
                                time_s: Some(t),
                            },
                            _ => Cell { status: "unreachable", distance_m: None, time_s: None },
                        };
                    }
                }
                done += 1;
                progress(done, total)?;
            }
        }
        Ok(Matrix { rows, chunks: total, algorithm: "timedistancematrix (exact one-to-many Dijkstra)" })
    }

    pub fn optimize(&self, r: &OptimizeRequest) -> Result<OptimizeResult, LocationError> {
        self.check_stops(&r.stops)?;
        if r.stops.len() > super::optimize::MAX_STOPS {
            return Err(LocationError::invalid(format!(
                "stop optimization is limited to {} stops ({} given)",
                super::optimize::MAX_STOPS,
                r.stops.len()
            )));
        }
        let pts: Vec<[f64; 2]> = r.stops.iter().map(|s| [s.lon, s.lat]).collect();
        let m = self.matrix(&pts, &pts, r.mode, r.objective, &mut |_, _| Ok(()))?;
        let cost: Vec<Vec<f64>> = m
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                row.iter()
                    .enumerate()
                    .map(|(j, c)| {
                        if i == j {
                            0.0
                        } else {
                            match r.objective {
                                Objective::Fastest => c.time_s.unwrap_or(f64::INFINITY),
                                Objective::Shortest => c.distance_m.unwrap_or(f64::INFINITY),
                            }
                        }
                    })
                    .collect()
            })
            .collect();
        let plan =
            super::optimize::optimize(&cost, r.keep_first, r.keep_last).map_err(LocationError::invalid)?;
        let stops: Vec<Stop> = plan.order.iter().map(|i| r.stops[*i].clone()).collect();
        let mut legs = Vec::new();
        for (k, w) in stops.windows(2).enumerate() {
            legs.push(self.leg(&w[0], &w[1], k, r.mode, r.objective)?);
        }
        let route = self.assemble(legs, r.mode, r.objective);
        let method_note = if plan.method == "exact" {
            "Exact: every order of the movable stops was compared.".to_string()
        } else {
            format!(
                "Heuristic (nearest neighbour, then 2-opt and or-opt local search): the order is improved but may not be the best possible. Exact search is used up to {} movable stops.",
                super::optimize::EXACT_MAX_FREE
            )
        };
        Ok(OptimizeResult {
            improved: plan.cost_after < plan.cost_before,
            order: plan.order,
            method: plan.method,
            method_note,
            metric: match r.objective {
                Objective::Fastest => "seconds",
                Objective::Shortest => "metres",
            },
            cost_before: plan.cost_before,
            cost_after: plan.cost_after,
            route,
        })
    }

    /// Isochrone polygons (approximate contours) for minutes (time) or kilometres (distance).
    pub fn isochrone(
        &self,
        origin: [f64; 2],
        mode: Mode,
        contours: &[f64],
        by_distance: bool,
    ) -> Result<Value, LocationError> {
        if !self.covers(origin[0], origin[1]) {
            return Err(self.coverage_error("The origin"));
        }
        let key = if by_distance { "distance" } else { "time" };
        let cs: Vec<Value> = contours.iter().map(|c| json!({ key: c })).collect();
        let req = json!({"locations": [{"lon": origin[0], "lat": origin[1]}], "costing": mode.costing(),
                         "contours": cs, "polygons": true, "generalize": 0, "denoise": 0.0});
        match self.call("isochrone", req)? {
            Ok(v) => Ok(v),
            Err((c, m)) if c == "valhalla_171" => Err(LocationError::new(
                "no_road_nearby",
                format!("the origin is not near a road usable by {}: {m}", mode.label()),
            )),
            Err((c, m)) => Err(LocationError::new("internal", format!("isochrone failed ({c}): {m}"))),
        }
    }

    /// Reachable edges with exact durations (s) and distances (m) up to the largest contour.
    pub fn expansion(
        &self,
        origin: [f64; 2],
        mode: Mode,
        limit: f64,
        by_distance: bool,
    ) -> Result<Vec<Edge>, LocationError> {
        if !self.covers(origin[0], origin[1]) {
            return Err(self.coverage_error("The origin"));
        }
        let contour =
            if by_distance { json!({"distance": limit / 1000.0}) } else { json!({"time": limit / 60.0}) };
        let req = json!({"action": "isochrone", "locations": [{"lon": origin[0], "lat": origin[1]}], "costing": mode.costing(),
                         "contours": [contour], "expansion_properties": ["duration", "distance"], "skip_opposites": true, "dedupe": true});
        let v = match self.call("expansion", req)? {
            Ok(v) => v,
            Err((c, m)) if c == "valhalla_171" => {
                return Err(LocationError::new(
                    "no_road_nearby",
                    format!("the origin is not near a road usable by {}: {m}", mode.label()),
                ));
            }
            Err((c, m)) => {
                return Err(LocationError::new("internal", format!("expansion failed ({c}): {m}")));
            }
        };
        let mut out = Vec::new();
        for f in v["features"].as_array().into_iter().flatten() {
            let coords: Vec<[f64; 2]> = f["geometry"]["coordinates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| Some([c.get(0)?.as_f64()?, c.get(1)?.as_f64()?]))
                .collect();
            let (Some(d), Some(m)) =
                (f["properties"]["duration"].as_f64(), f["properties"]["distance"].as_f64())
            else {
                continue;
            };
            let value = if by_distance { m } else { d };
            if value <= limit && coords.len() >= 2 {
                out.push((coords, d, m));
            }
        }
        Ok(out)
    }
}

/// Straight-line distance helper shared with nearest-facility ranking.
pub fn straight_m(a: [f64; 2], b: [f64; 2]) -> f64 {
    geodesic_m(a, b)
}

/// Resolve the routing product of a catalogue on this device.
pub fn graph_from_catalog(catalog: &Value, file: &dyn Fn(&str) -> Option<PathBuf>) -> Option<RoutingGraph> {
    let p = catalog.get("products")?.get("routing")?;
    let tar = file(p["path"].as_str()?)?;
    let config = file(p["config"].as_str()?)?;
    let bbox: [f64; 4] = serde_json::from_value(p["coverage"]["bbox"].clone()).ok()?;
    Some(RoutingGraph {
        tar,
        config,
        bbox,
        region: p["coverage"]["region"].as_str().unwrap_or_default().to_string(),
        buffer_m: p["coverage"]["bufferM"].as_f64().unwrap_or(0.0),
        osm_revision: p["osmRevision"].as_str().unwrap_or_default().to_string(),
        osm_timestamp: p["osmTimestamp"].as_str().unwrap_or_default().to_string(),
        valhalla: p["builder"].as_str().unwrap_or_default().to_string(),
        dataset_version: catalog["version"].as_str().unwrap_or_default().to_string(),
        sha256: p["sha256"].as_str().unwrap_or_default().to_string(),
    })
}

pub fn path_exists(p: &Path) -> bool {
    p.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polyline6() {
        // From the routing proof: A (-30, 40) → (-29.988273, 40).
        let pts = decode_polyline6("__lhkA~v`fx@?}{U");
        assert_eq!(pts.len(), 2);
        assert!((pts[0][0] + 30.0).abs() < 1e-9 && (pts[0][1] - 40.0).abs() < 1e-9);
        assert!((pts[1][0] + 29.988273).abs() < 1e-9);
    }
}
