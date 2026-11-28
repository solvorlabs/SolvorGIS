//! Place search and reverse lookup on an index built from the OSM fixture, routing
//! against the turn-restriction oracle through the packaged worker, and WorldPop estimates
//! with the count-preserving rule.
//!
//! The routing cases need the routing worker (`workers/routing/build.py`) and the oracle graph
//! (`pipelines/public-data/build_graphs.py`); they are skipped with a message when either is
//! missing (the routing CI job and the location gate build both).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, atomic::AtomicBool},
};

use serde_json::{Value, json};
use solvor_workspace_data::{
    analysis::{AnalysisSpec, Ctx, LayerFile, Options, ToolSpec},
    location::{
        index::{self, IndexMeta},
        population::{PopField, PopStyle, PopYear, PopulationProduct, estimate, map},
        routing::{Mode, Objective, OptimizeRequest, RouteRequest, Router, RoutingGraph, Stop, worker_exe},
        search::{ReverseQuery, SearchIndex, SearchQuery},
    },
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solvor-location-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// One index for all search tests (built once from the fixture extract).
fn idx() -> &'static SearchIndex {
    static I: OnceLock<SearchIndex> = OnceLock::new();
    I.get_or_init(|| {
        let out = scratch("index").join("fixture.sqlite");
        let meta = IndexMeta {
            region: "Delft centre (fixture)".into(),
            bbox: [4.35, 52.003, 4.366, 52.014],
            osm_revision: "fixture".into(),
            osm_timestamp: "2026-11-17T21:32:47Z".into(),
            source_sha256: "fixture".into(),
        };
        let stats = index::build(&root().join("fixtures/small/osm/delft.osm.pbf"), &out, &meta).unwrap();
        assert!(stats.addresses > 5000 && stats.pois > 500 && stats.streets > 100, "{stats:?}");
        SearchIndex::open(&out, Some("fixture"), "test").unwrap()
    })
}

fn q(text: &str) -> SearchQuery {
    SearchQuery { q: text.into(), ..Default::default() }
}

#[test]
fn index_refuses_a_foreign_revision() {
    let _ = idx();
    let path = std::env::temp_dir()
        .join(format!("solvor-location-index-{}", std::process::id()))
        .join("fixture.sqlite");
    let e = SearchIndex::open(&path, Some("osm-zh-other"), "test").err().unwrap();
    assert!(format!("{e:#}").contains("catalogue lists osm-zh-other"), "{e:#}");
}

#[test]
fn forward_search_places_pois_and_aliases() {
    let r = idx().search(&q("Oude Kerk")).unwrap();
    let h = &r.hits[0];
    assert_eq!((h.name.as_str(), h.kind.as_str(), h.matched.as_str()), ("Oude Kerk", "poi", "name"));
    assert_eq!(h.match_quality, 1.0);
    assert!(h.label.contains("Heilige Geestkerkhof 25"));
    assert_eq!(h.provenance.source, "OpenStreetMap");
    assert!(h.provenance.url.starts_with("https://www.openstreetmap.org/"));
    // The data set layer that holds the same feature (highlight on the map).
    assert_eq!(h.feature.as_ref().unwrap().layer, "osm.buildings");
    // Accents, case and spacing are normalized; the original spelling is kept.
    let r = idx().search(&q("  SOCIETEIT   confide ")).unwrap();
    let h = &r.hits[0];
    assert_eq!(h.name, "C.S.R. Delft");
    assert_eq!(h.matched, "alias:alt_name");
    assert!(h.aliases.iter().any(|a| a["value"] == "Sociëteit Confide"));
    let r = idx().search(&q("cafe")).unwrap();
    assert_eq!(r.parsed.category.as_deref(), Some("amenity=cafe"));
    assert!(
        r.hits.iter().take(5).all(|h| h.class == "amenity=cafe"),
        "a category term finds that category first"
    );
    let r = idx().search(&q("cafe de volder")).unwrap();
    assert_eq!(r.hits[0].name, "Café de Volder", "accented names match an unaccented query");
    // Places outrank streets that merely start with the same word.
    let r = idx().search(&q("Binnenstad")).unwrap();
    assert_eq!(r.hits[0].kind, "place");
    // English alias of a place.
    let r = idx().search(&q("City Centre")).unwrap();
    assert_eq!(r.hits[0].name, "Binnenstad");
}

#[test]
fn addresses_partial_addresses_and_postcodes() {
    let r = idx().search(&q("Markt 87")).unwrap();
    assert_eq!(r.parsed.housenumber.as_deref(), Some("87"));
    let h = &r.hits[0];
    assert_eq!((h.street.as_deref(), h.housenumber.as_deref()), (Some("Markt"), Some("87")));
    assert!((h.lon - 4.358595).abs() < 1e-6 && (h.lat - 52.0115073).abs() < 1e-6);
    assert!(h.partial.is_none());
    // A house number that is not mapped: the street, labelled as a partial match.
    let r = idx().search(&q("Oude Delft 9999")).unwrap();
    let h = &r.hits[0];
    assert_eq!((h.kind.as_str(), h.name.as_str()), ("street", "Oude Delft"));
    assert!(h.partial.as_deref().unwrap().contains("9999"), "{:?}", h.partial);
    assert_eq!(h.match_quality, 0.6);
    // Postcode split or joined.
    for pc in ["2611 GS", "2611GS"] {
        let r = idx().search(&q(&format!("Markt 87 {pc}"))).unwrap();
        assert_eq!(r.parsed.postcode.as_deref(), Some("2611gs"));
        assert_eq!(r.hits[0].housenumber.as_deref(), Some("87"), "{pc}");
    }
}

#[test]
fn category_and_nearby_search() {
    let near = [4.3572, 52.0118];
    let r = idx()
        .search(&SearchQuery {
            q: "apotheek".into(),
            near: Some(near),
            radius_m: Some(1500.0),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.parsed.category.as_deref(), Some("amenity=pharmacy"));
    assert_eq!(r.hits[0].name, "Hof van Delft Apotheek");
    assert!(r.hits[0].distance_m.unwrap() < 400.0);
    let r = idx()
        .search(&SearchQuery {
            q: "cafe".into(),
            near: Some(near),
            radius_m: Some(300.0),
            ..Default::default()
        })
        .unwrap();
    let ds: Vec<f64> =
        r.hits.iter().filter(|h| h.matched == "category").filter_map(|h| h.distance_m).collect();
    assert!(!ds.is_empty() && ds.windows(2).all(|w| w[0] <= w[1]), "nearest first: {ds:?}");
    assert!(ds.iter().all(|d| *d <= 300.0));
}

#[test]
fn reverse_lookup_units_categories_and_coverage() {
    // The Markt 87 address point itself.
    let r = idx()
        .reverse(&ReverseQuery {
            lon: 4.358595,
            lat: 52.0115073,
            kinds: Some(vec!["address".into()]),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.nearest[0].hit.label, "Markt 87, 2611GS Delft");
    assert!(r.nearest[0].distance < 0.5);
    assert_eq!(r.ranked_by, "straight line");
    // Nearest pharmacy in km.
    let r = idx()
        .reverse(&ReverseQuery {
            lon: 4.3572,
            lat: 52.0118,
            category: Some("pharmacy".into()),
            units: Some("km".into()),
            ..Default::default()
        })
        .unwrap();
    let n = &r.nearest[0];
    assert_eq!(n.hit.name, "Hof van Delft Apotheek");
    assert_eq!(n.units, "km");
    assert!((n.distance * 1000.0 - n.hit.distance_m.unwrap()).abs() < 1.0);
    // Street distance is measured to the street line, not its label point.
    let r = idx()
        .reverse(&ReverseQuery {
            lon: 4.3586,
            lat: 52.0118,
            kinds: Some(vec!["street".into()]),
            ..Default::default()
        })
        .unwrap();
    assert!(r.nearest[0].hit.distance_m.unwrap() < 60.0, "{:?}", r.nearest[0].hit.distance_m);
    // Nothing nearby, unknown category, outside the region.
    let r = idx()
        .reverse(&ReverseQuery {
            lon: 4.3586,
            lat: 52.0118,
            category: Some("amenity=fuel".into()),
            radius_m: Some(50.0),
            ..Default::default()
        })
        .unwrap();
    assert!(r.nearest.is_empty() && r.message.unwrap().contains("Nothing found within 50 m"));
    assert!(
        idx()
            .reverse(&ReverseQuery {
                lon: 4.3586,
                lat: 52.0118,
                category: Some("spaceport".into()),
                ..Default::default()
            })
            .is_err()
    );
    let r = idx().reverse(&ReverseQuery { lon: 5.0, lat: 52.37, ..Default::default() }).unwrap();
    assert_eq!(r.coverage.inside, Some(false));
    assert!(r.message.unwrap().contains("outside the installed search region"));
    let r = idx().search(&q("Amsterdam Centraal")).unwrap();
    assert!(r.hits.is_empty() && r.message.unwrap().contains("not covered"));
}

// ------------------------------------------------------------------ routing (oracle graph)

fn oracle() -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(root().join("fixtures/small/osm/synthetic-restrictions.expected.json"))
            .unwrap(),
    )
    .unwrap()
}

fn router() -> Option<Router> {
    let g = root().join(".build/graphs/synthetic");
    let exe = worker_exe();
    if !g.join("tiles.tar").exists() || exe.is_none() {
        eprintln!("SKIP routing: worker {:?} or graph {} missing", exe, g.display());
        return None;
    }
    let graph = RoutingGraph {
        tar: g.join("tiles.tar"),
        config: g.join("valhalla.json"),
        bbox: [-30.01, 39.99, -29.94, 40.05],
        region: "synthetic oracle".into(),
        buffer_m: 0.0,
        osm_revision: "synthetic".into(),
        osm_timestamp: "2026-11-19T00:00:00Z".into(),
        valhalla: "3.9.3".into(),
        dataset_version: "test".into(),
        sha256: "synthetic0000".into(),
    };
    Some(Router::new(graph, exe.unwrap()))
}

fn stop(o: &Value, n: &str) -> Stop {
    Stop {
        lon: o["nodes"][n][0].as_f64().unwrap(),
        lat: o["nodes"][n][1].as_f64().unwrap(),
        name: Some(n.into()),
    }
}

fn passes(shape: &[[f64; 2]], o: &Value, n: &str) -> bool {
    let p = [o["nodes"][n][0].as_f64().unwrap(), o["nodes"][n][1].as_f64().unwrap()];
    shape.iter().any(|c| solvor_workspace_data::location::search::geodesic_m(*c, p) < 15.0)
}

#[test]
fn routes_follow_the_oracle() {
    let Some(r) = router() else { return };
    let o = oracle();
    let close = |a: f64, b: f64| (a - b).abs() <= 0.03 * b;
    let run = |a: &str, b: &str, mode: Mode, objective: Objective| {
        r.route(&RouteRequest { stops: vec![stop(&o, a), stop(&o, b)], mode, objective }).unwrap()
    };
    let fast = run("A", "B", Mode::Car, Objective::Fastest);
    let short = run("A", "B", Mode::Car, Objective::Shortest);
    assert!(
        close(fast.distance_m, 2200.0)
            && passes(&fast.legs[0].shape, &o, "C")
            && passes(&fast.legs[0].shape, &o, "D")
    );
    assert!(close(short.distance_m, 1000.0) && !passes(&short.legs[0].shape, &o, "C"));
    assert!(
        fast.time_s < short.time_s && fast.distance_m > short.distance_m,
        "time and distance objectives differ"
    );
    assert!(fast.time_model.starts_with("static travel time"));
    // One-way: car detours via H, G; walking may go against the one-way.
    let car = run("F", "E", Mode::Car, Objective::Fastest);
    assert!(close(car.distance_m, 1800.0) && passes(&car.legs[0].shape, &o, "H"));
    assert!(close(run("F", "E", Mode::Walk, Objective::Shortest).distance_m, 800.0));
    // No left turn at K for cars.
    let turn = run("J", "L", Mode::Car, Objective::Fastest);
    assert!(close(turn.distance_m, 1406.2) && passes(&turn.legs[0].shape, &o, "M"));
    assert!(close(run("J", "L", Mode::Walk, Objective::Shortest).distance_m, 1300.0));
    // Footway: walking direct, cycling around.
    assert!(close(run("P", "Q", Mode::Walk, Objective::Shortest).distance_m, 600.0));
    assert!(close(run("P", "Q", Mode::Bike, Objective::Shortest).distance_m, 1600.0));
    // Multi-stop with an unreachable leg: the other legs still show.
    let multi = r
        .route(&RouteRequest {
            stops: vec![stop(&o, "E"), stop(&o, "F"), stop(&o, "U")],
            mode: Mode::Car,
            objective: Objective::Fastest,
        })
        .unwrap();
    assert_eq!(multi.legs.len(), 2);
    assert!(multi.legs[0].reachable && !multi.legs[1].reachable);
    assert!(multi.legs[1].reason.as_deref().unwrap().contains("no car route connects stop 2 to stop 3"));
    assert_eq!(multi.unreachable_legs, 1);
    assert!(close(multi.distance_m, 800.0));
    // Outside the graph: a typed coverage error naming the region.
    let far = Stop { lon: -29.0, lat: 41.0, name: Some("far".into()) };
    let e = r
        .route(&RouteRequest {
            stops: vec![stop(&o, "A"), far],
            mode: Mode::Car,
            objective: Objective::Fastest,
        })
        .unwrap_err();
    assert_eq!(e.code, "offline_coverage");
    assert!(e.message.contains("synthetic oracle"));
}

#[test]
fn matrix_optimize_and_service_areas() {
    let Some(r) = router() else { return };
    let o = oracle();
    let p = |n: &str| [o["nodes"][n][0].as_f64().unwrap(), o["nodes"][n][1].as_f64().unwrap()];
    let m = r
        .matrix(
            &[p("A"), p("E"), [-29.0, 41.0]],
            &[p("B"), p("F")],
            Mode::Car,
            Objective::Fastest,
            &mut |_, _| Ok(()),
        )
        .unwrap();
    assert_eq!(m.rows.len(), 3);
    assert!((m.rows[0][0].distance_m.unwrap() - 2200.0).abs() < 66.0);
    assert_eq!(m.rows[0][1].status, "unreachable");
    assert!(m.rows[0][1].distance_m.is_none() && m.rows[0][1].time_s.is_none());
    assert_eq!(m.rows[1][0].status, "unreachable");
    assert!((m.rows[1][1].distance_m.unwrap() - 800.0).abs() < 24.0);
    assert_eq!(m.rows[2][0].status, "out_of_coverage");
    // Stop order: A, {B, C}, D → A, C, B, D with fixed ends, exact.
    let names = ["A", "B", "C", "D"];
    let opt = r
        .optimize(&OptimizeRequest {
            stops: names.iter().map(|n| stop(&o, n)).collect(),
            mode: Mode::Car,
            objective: Objective::Fastest,
            keep_first: true,
            keep_last: true,
        })
        .unwrap();
    let got: Vec<&str> = opt.order.iter().map(|i| names[*i]).collect();
    assert_eq!(got, vec!["A", "C", "B", "D"]);
    assert_eq!(opt.method, "exact");
    assert!(opt.improved && opt.cost_after < opt.cost_before);
    // Exact service area 30 s: reaches C, not D or B.
    let edges = r.expansion(p("A"), Mode::Car, 30.0, false).unwrap();
    let reached = |n: &str| {
        edges.iter().any(|(c, _, _)| {
            solvor_workspace_data::location::search::geodesic_m(*c.last().unwrap(), p(n)) < 5.0
        })
    };
    assert!(reached("C") && !reached("D") && !reached("B"));
    assert!(edges.iter().all(|(_, t, _)| *t <= 30.0));
    // Isochrone polygons are produced (approximate; robust points only).
    let iso = r.isochrone(p("A"), Mode::Car, &[0.5], false).unwrap();
    assert_eq!(iso["features"].as_array().unwrap().len(), 1);
}

// ------------------------------------------------------------------ population

fn product() -> PopulationProduct {
    let path = root().join("fixtures/small/raster/worldpop_delft_2025.tif");
    PopulationProduct {
        logical_id: "worldpop.population".into(),
        product: "WorldPop fixture".into(),
        units: "people".into(),
        licence: "CC-BY-4.0".into(),
        attribution: "WorldPop".into(),
        resolution: "3 arc-seconds".into(),
        default_year: 2025,
        years: vec![PopYear {
            year: 2025,
            fields: vec![PopField {
                id: "total".into(),
                label: "Total".into(),
                path,
                source: "fixture".into(),
            }],
        }],
        dataset_version: "test".into(),
        revision: "fixture".into(),
    }
}

fn zones(dir: &Path, polys: &[&str]) -> LayerFile {
    let path = dir.join("zones.geojson");
    let feats: Vec<Value> = polys
        .iter()
        .enumerate()
        .map(|(i, wkt)| {
            let g = gdal::vector::Geometry::from_wkt(wkt).unwrap();
            json!({"type": "Feature", "properties": {"name": format!("z{i}")}, "geometry": serde_json::from_str::<Value>(&g.json().unwrap()).unwrap()})
        })
        .collect();
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({"type": "FeatureCollection", "features": feats})).unwrap(),
    )
    .unwrap();
    LayerFile { path, layer: "zones".into(), label: "zones".into() }
}

fn ctx(dir: &Path) -> Ctx {
    for sub in ["a", "b", "c", "d", "e", "m1", "m2", "scratch"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    Ctx::new(Arc::new(AtomicBool::new(false)), dir.join("scratch"), u64::MAX, Box::new(|_| {}))
}

#[test]
fn population_totals_are_count_preserving() {
    let d = scratch("pop");
    let p = product();
    // The fixture grid is about 4.33–4.39 E, 51.99–52.03 N: a polygon over all of it holds every person.
    let whole = zones(&d, &["POLYGON((4.32 51.98,4.40 51.98,4.40 52.04,4.32 52.04,4.32 51.98))"]);
    let out = estimate(&whole, &p, None, &["total".into()], &Options::default(), &d.join("a"), &mut ctx(&d))
        .unwrap();
    assert!((out.stats["total"].as_f64().unwrap() - 93_797.9).abs() < 0.5, "{}", out.stats["total"]);
    assert_eq!(out.stats["year"], 2025);
    assert_eq!(out.stats["rule"], "fractional cell coverage (count-preserving)");
    // Two halves split through cells (not on a cell edge) add up to the whole.
    let halves = zones(
        &d,
        &[
            "POLYGON((4.32 51.98,4.3604 51.98,4.3604 52.04,4.32 52.04,4.32 51.98))",
            "POLYGON((4.3604 51.98,4.40 51.98,4.40 52.04,4.3604 52.04,4.3604 51.98))",
        ],
    );
    let out2 =
        estimate(&halves, &p, Some(2025), &["total".into()], &Options::default(), &d.join("b"), &mut ctx(&d))
            .unwrap();
    let zones_total: f64 = out2.stats["perZone"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["values"]["total"].as_f64().unwrap())
        .sum();
    assert!((zones_total - 93_797.9).abs() < 0.5, "{zones_total}");
    // A footprint beyond the grid is flagged.
    let beyond = zones(&d, &["POLYGON((4.38 52.02,4.40 52.02,4.40 52.035,4.38 52.035,4.38 52.02))"]);
    let out3 =
        estimate(&beyond, &p, None, &["total".into()], &Options::default(), &d.join("c"), &mut ctx(&d))
            .unwrap();
    assert_eq!(out3.stats["partialZones"], 1);
    // A year or field the product does not have is refused with what is available.
    let e =
        estimate(&whole, &p, Some(2020), &["total".into()], &Options::default(), &d.join("d"), &mut ctx(&d))
            .unwrap_err();
    assert!(e.message.contains("available years: 2025"), "{}", e.message);
    let e = estimate(&whole, &p, None, &["female".into()], &Options::default(), &d.join("e"), &mut ctx(&d))
        .unwrap_err();
    assert!(e.message.contains("available: total"), "{}", e.message);
    // Count and density maps keep the people count; density divides by cell area.
    let cnt = map(&p, None, "total", PopStyle::Count, None, &d.join("m1"), &mut ctx(&d)).unwrap();
    assert!((cnt.stats["totalPeople"].as_f64().unwrap() - 93_797.9).abs() < 0.5);
    let den = map(&p, None, "total", PopStyle::Density, None, &d.join("m2"), &mut ctx(&d)).unwrap();
    let max_density = den.stats["bands"][0]["max"].as_f64().unwrap();
    let max_count = cnt.stats["bands"][0]["max"].as_f64().unwrap();
    // A 3″ cell at 52° N is ≈ 0.00528 km².
    assert!((max_density / max_count - 1.0 / 0.00528).abs() < 2.0, "{max_density} {max_count}");
}

#[test]
fn tool_specs_round_trip() {
    for v in [
        json!({"tool": "odMatrix", "origins": {"kind": "dataset", "id": "a"}, "destinations": {"kind": "dataset", "id": "b"}, "mode": "walk", "objective": "shortest"}),
        json!({"tool": "isochrone", "origin": [4.35, 52.01], "contours": [5, 10]}),
        json!({"tool": "serviceArea", "origin": [4.35, 52.01], "mode": "bike", "contours": [5], "footprintM": 50}),
        json!({"tool": "population", "zones": {"kind": "step", "step": 0}, "fields": ["total", "female"]}),
        json!({"tool": "populationMap", "year": 2020, "style": "density"}),
    ] {
        let s: AnalysisSpec = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(s.tool.name(), v["tool"].as_str().unwrap());
        let back = serde_json::to_value(&s).unwrap();
        let again: AnalysisSpec = serde_json::from_value(back).unwrap();
        assert_eq!(again, s);
        assert!(!matches!(s.tool, ToolSpec::Buffer { .. }));
    }
    let s: AnalysisSpec = serde_json::from_value(json!({"tool": "populationMap"})).unwrap();
    assert!(matches!(s.tool, ToolSpec::PopulationMap { ref field, .. } if field == "total"));
    assert!(s.tool.produces_raster() && s.tool.needs_population() && !s.tool.needs_routing());
}

#[test]
fn dataset_products_open_and_answer() {
    // The current data set build, when present (CI builds it in the gate jobs).
    let Some(rootd) = solvor_gis_engine::dataset::dev_dataset_root(&root(), "solvor-delft") else {
        eprintln!("SKIP: no data set build");
        return;
    };
    let (ds, _) = solvor_gis_engine::dataset::DataSet::open(&rootd, false).unwrap();
    if ds.catalog.get("products").is_none() {
        eprintln!("SKIP: data set predates the search, routing and population products");
        return;
    }
    let svc = solvor_workspace_data::location::LocationService::from_catalog(&ds.catalog, &|rel| {
        ds.file(rel).map(|f| f.0)
    });
    assert!(svc.search.is_some(), "{:?}", svc.missing);
    assert!(svc.population.is_some(), "{:?}", svc.missing);
    let r = svc.search(&q("Stadhuis Delft")).unwrap();
    assert_eq!(r.hits[0].name, "Stadhuis Delft");
    // In a whole city every address mentions the city: the street must still be found for a
    // partial address.
    let r = svc.search(&q("Oude Delft 9999")).unwrap();
    assert_eq!(r.hits[0].kind, "street");
    assert!(r.hits[0].partial.is_some());
    let info = svc.info();
    assert_eq!(info["routing"]["bufferM"], 2000.0);
    if worker_exe().is_none() {
        eprintln!("SKIP routing: no worker");
        return;
    }
    let router = svc.router().unwrap();
    let a = Stop { lon: 4.3565807, lat: 52.0075518, name: Some("station".into()) };
    let b = Stop { lon: 4.358595, lat: 52.0115073, name: Some("Markt 87".into()) };
    for mode in [Mode::Car, Mode::Walk, Mode::Bike] {
        let rr = router
            .route(&RouteRequest { stops: vec![a.clone(), b.clone()], mode, objective: Objective::Fastest })
            .unwrap();
        assert!(
            rr.reachable && rr.distance_m > 400.0 && rr.distance_m < 3000.0,
            "{mode:?} {}",
            rr.distance_m
        );
    }
}
