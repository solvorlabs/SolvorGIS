//! Cartography: renderer, label and legend rules shared with the map (tests/cartography/cases.json),
//! field summaries and chart aggregates, label collision, and a print scene exported to every
//! format with each file read back.

use std::path::{Path, PathBuf};

use gdal::{
    DriverManager,
    spatial_ref::{AxisMappingStrategy, SpatialRef},
    vector::{Feature, Geometry, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
};
use serde_json::{Value, json};
use solvor_print_export::{
    Rect,
    map::{Element, LabelItem, MapScene, PageSpec},
};
use solvor_workspace_data::cartography::{
    self, ExportFormat, ExportRequest,
    print::{PrintInputs, build_scene, merc},
    source::Source,
    stats::{AggregateRequest, aggregate, summarize},
    style::{Renderer, feature_color, label_text, legend_entries, scale_for_zoom, zoom_for_scale},
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("solvor-carto-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn shared_cases_match_the_map() {
    let cases: Value =
        serde_json::from_str(&std::fs::read_to_string(root().join("tests/cartography/cases.json")).unwrap())
            .unwrap();
    for c in cases["renderers"].as_array().unwrap() {
        let r: Renderer = serde_json::from_value(c["renderer"].clone()).unwrap();
        let fallback = c["fallback"].as_str().unwrap();
        for f in c["features"].as_array().unwrap() {
            let props = f["props"].as_object().unwrap();
            let got = feature_color(Some(&r), props, fallback, None);
            assert_eq!(got.as_deref(), f["color"].as_str(), "{} {props:?}", c["name"]);
        }
        let legend: Vec<(String, String)> =
            legend_entries(Some(&r), "Layer", c["geometry"].as_str().unwrap(), fallback)
                .into_iter()
                .map(|e| (e.label, e.color))
                .collect();
        let want: Vec<(String, String)> = c["legend"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e[0].as_str().unwrap().to_string(), e[1].as_str().unwrap().to_string()))
            .collect();
        assert_eq!(legend, want, "{}", c["name"]);
    }
    for l in cases["labels"].as_array().unwrap() {
        let got = label_text(l["template"].as_str().unwrap(), l["props"].as_object().unwrap());
        assert_eq!(got.as_deref(), l["text"].as_str(), "{}", l["template"]);
    }
    for s in cases["scale"].as_array().unwrap() {
        let (z, lat, want) =
            (s["zoom"].as_f64().unwrap(), s["lat"].as_f64().unwrap(), s["scale"].as_f64().unwrap());
        assert!((scale_for_zoom(z, lat) - want).abs() < 0.06, "{z} {lat}");
        assert!((zoom_for_scale(want, lat) - z).abs() < 1e-4);
    }
}

fn points_gpkg(dir: &Path) -> PathBuf {
    let path = dir.join("pts.gpkg");
    let drv = DriverManager::get_driver_by_name("GPKG").unwrap();
    let mut ds = drv.create_vector_only(&path).unwrap();
    let mut srs = SpatialRef::from_epsg(4326).unwrap();
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let lyr = ds
        .create_layer(LayerOptions {
            name: "pts",
            srs: Some(&srs),
            ty: OGRwkbGeometryType::wkbPoint,
            options: None,
        })
        .unwrap();
    lyr.create_defn_fields(&[("class", OGRFieldType::OFTString), ("value", OGRFieldType::OFTReal)]).unwrap();
    // 10 points: class a ×5 (values 1..5), b ×3 (10, 20, null), null class ×2.
    let rows: Vec<(Option<&str>, Option<f64>)> = vec![
        (Some("a"), Some(1.0)),
        (Some("a"), Some(2.0)),
        (Some("a"), Some(3.0)),
        (Some("a"), Some(4.0)),
        (Some("a"), Some(5.0)),
        (Some("b"), Some(10.0)),
        (Some("b"), Some(20.0)),
        (Some("b"), None),
        (None, Some(7.0)),
        (None, None),
    ];
    for (i, (c, v)) in rows.iter().enumerate() {
        let mut f = Feature::new(lyr.defn()).unwrap();
        f.set_geometry(Geometry::from_wkt(&format!("POINT({} 52.0)", 4.35 + i as f64 * 0.001)).unwrap())
            .unwrap();
        if let Some(c) = c {
            f.set_field_string(0, c).unwrap();
        }
        if let Some(v) = v {
            f.set_field_double(1, *v).unwrap();
        }
        f.create(&lyr).unwrap();
    }
    path
}

#[test]
fn bounded_file_scan_keeps_feature_ids_and_properties_in_order() {
    let d = scratch("bounded-scan");
    let src = Source::File { path: points_gpkg(&d), layer: "pts".into() };
    let fields = ["class"].into_iter().collect();
    let bbox = [4.3525, 51.999, 4.3585, 52.001];
    let mut ids = Vec::new();
    src.scan_fields(Some(bbox), true, Some(&fields), &mut |fid, props, geom| {
        assert_eq!(props.len(), 1);
        assert_eq!(props["class"], if fid <= 5 { json!("a") } else { json!("b") });
        let geom = geom.unwrap();
        let (x, y, _) = geom.get_point(0);
        assert!((x - (4.35 + (fid - 1) as f64 * 0.001)).abs() < 1e-12);
        assert_eq!(y, 52.0);
        assert_eq!(geom.spatial_ref().unwrap().auth_code().unwrap(), 4326);
        ids.push(fid);
        Ok(ids.len() < 4)
    })
    .unwrap();
    assert_eq!(ids, [4, 5, 6, 7]);
}

#[test]
fn summaries_and_aggregates() {
    let d = scratch("stats");
    let src = Source::File { path: points_gpkg(&d), layer: "pts".into() };
    let s = summarize(&src, "value", None, &[]).unwrap();
    assert_eq!((s.kind.as_str(), s.rows, s.count, s.nulls), ("numeric", 10, 8, 2));
    assert_eq!((s.min, s.max), (Some(1.0), Some(20.0)));
    assert_eq!(s.sample, vec![1.0, 2.0, 3.0, 4.0, 5.0, 7.0, 10.0, 20.0]);
    assert!(!s.sampled);
    let c = summarize(&src, "class", None, &[]).unwrap();
    assert_eq!(c.kind, "text");
    assert_eq!(c.categories, vec![("a".into(), 5), ("b".into(), 3)]);
    assert!(summarize(&src, "nope", None, &[]).is_err());
    // Choropleth ratio: value / value is 1 wherever the denominator exists and is not zero.
    let r = summarize(&src, "value", Some("value"), &[]).unwrap();
    assert_eq!((r.count, r.nulls, r.min, r.max), (8, 2, Some(1.0), Some(1.0)));
    // Bar: counts per class, nulls apart, each row selects exactly its features.
    let bar = aggregate(
        &src,
        &AggregateRequest { r#type: "bar".into(), field: "class".into(), ..Default::default() },
    )
    .unwrap();
    assert_eq!(
        bar.rows.iter().map(|r| (r.key.as_str(), r.count)).collect::<Vec<_>>(),
        vec![("a", 5), ("b", 3)]
    );
    assert_eq!((bar.total, bar.nulls), (10, 2));
    let sum = aggregate(
        &src,
        &AggregateRequest {
            r#type: "bar".into(),
            field: "class".into(),
            value_op: Some("sum".into()),
            value_field: Some("value".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(sum.rows[0].value, Some(15.0));
    assert_eq!(sum.rows[1].value, Some(30.0));
    // The row's conditions used as a cross-filter give the same count.
    let filtered = aggregate(
        &src,
        &AggregateRequest {
            r#type: "bar".into(),
            field: "class".into(),
            filter: bar.rows[1].conditions.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(filtered.rows.len(), 1);
    assert_eq!(filtered.rows[0].count, 3);
    // Histogram: 2 bins over 1..20 (width 9.5): 1–5, 7 and 10 in the first; 20 in the last (upper edge included).
    let h = aggregate(
        &src,
        &AggregateRequest {
            r#type: "histogram".into(),
            field: "value".into(),
            bins: Some(2),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(h.rows.iter().map(|r| r.count).collect::<Vec<_>>(), vec![7, 1]);
    assert_eq!(h.rows[1].conditions[1].op, "le");
    // Selection overlay: only fids 1 and 6.
    let sel = aggregate(
        &src,
        &AggregateRequest {
            r#type: "bar".into(),
            field: "class".into(),
            fids: Some(vec![1, 6]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(sel.rows.iter().map(|r| r.count).collect::<Vec<_>>(), vec![1, 1]);
}

#[test]
fn labels_never_overlap_and_stay_in_the_frame() {
    let d = scratch("labels");
    let c = merc(4.36, 52.01);
    let lab = |x: f64, text: &str, priority: i64| LabelItem {
        text: text.into(),
        x,
        y: c[1],
        size_pt: 10.0,
        color: [0.0, 0.0, 0.0, 1.0],
        halo: [1.0, 1.0, 1.0, 1.0],
        priority,
        anchor: "center".into(),
        allow_overlap: false,
    };
    let scene = MapScene {
        page: PageSpec { width_mm: 100.0, height_mm: 80.0, background: Some([1.0, 1.0, 1.0, 1.0]) },
        frame: Rect { x_mm: 10.0, y_mm: 10.0, w_mm: 80.0, h_mm: 60.0 },
        center: c,
        mpp_mm: 10.0,
        bearing_deg: 0.0,
        layers: vec![],
        // Two labels 2 mm apart (they overlap), one far away, one outside the frame.
        labels: vec![
            lab(c[0], "Second priority", 2),
            lab(c[0] + 20.0, "First priority", 1),
            lab(c[0] + 300.0, "Far", 3),
            lab(c[0] + 5000.0, "Outside", 4),
        ],
        elements: vec![Element::ScaleBar {
            rect: Rect { x_mm: 10.0, y_mm: 72.0, w_mm: 40.0, h_mm: 6.0 },
            units: "metric".into(),
            size_pt: 7.0,
        }],
        title: "labels".into(),
        digest: String::new(),
    };
    let r = cartography::export_scene(
        &scene,
        Default::default(),
        &ExportRequest { format: ExportFormat::Png, dpi: Some(100.0), quality: None, transparent: false },
        &d,
        "labels",
    )
    .unwrap();
    assert_eq!((r.report.labels_placed, r.report.labels_skipped), (2, 2));
    // 1 mm = 10 m projected = 10·cos 52.01° ≈ 6.155 m on the ground; 40 mm·0.85 ≈ 209 m → 200 m.
    assert!(r.report.scale_bar.as_deref().unwrap().starts_with("200 m"), "{:?}", r.report.scale_bar);
}

/// Dark pixels (luminance below 100) of an RGBA PNG inside a page rectangle, at `px_mm` pixels per mm.
fn ink(path: &Path, px_mm: f64, x_mm: f64, y_mm: f64, w_mm: f64, h_mm: f64) -> usize {
    let ds = gdal::Dataset::open(path).unwrap();
    let (x0, y0) = ((x_mm * px_mm) as isize, (y_mm * px_mm) as isize);
    let (w, h) = ((w_mm * px_mm) as usize, (h_mm * px_mm) as usize);
    let band = |i: usize| {
        ds.rasterband(i).unwrap().read_as::<u8>((x0, y0), (w, h), (w, h), None).unwrap().data().to_vec()
    };
    let (r, g, b) = (band(1), band(2), band(3));
    (0..r.len())
        .filter(|&i| 0.299 * f64::from(r[i]) + 0.587 * f64::from(g[i]) + 0.114 * f64::from(b[i]) < 100.0)
        .count()
}

#[test]
fn north_arrow_turns_with_the_map_and_annotations_point_at_their_place() {
    let d = scratch("elements");
    let c = merc(4.36, 52.01);
    let target = [c[0] + 150.0, c[1] - 120.0];
    let scene = |bearing: f64| MapScene {
        page: PageSpec { width_mm: 100.0, height_mm: 80.0, background: Some([1.0, 1.0, 1.0, 1.0]) },
        frame: Rect { x_mm: 10.0, y_mm: 10.0, w_mm: 80.0, h_mm: 60.0 },
        center: c,
        mpp_mm: 10.0,
        bearing_deg: bearing,
        layers: vec![],
        labels: vec![],
        elements: vec![
            Element::NorthArrow { rect: Rect { x_mm: 76.0, y_mm: 12.0, w_mm: 12.0, h_mm: 18.0 } },
            Element::Annotation {
                rect: Rect { x_mm: 15.0, y_mm: 15.0, w_mm: 30.0, h_mm: 8.0 },
                text: "Markt".into(),
                size_pt: 9.0,
                target: Some(target),
            },
        ],
        title: "elements".into(),
        digest: String::new(),
    };
    // 254 dpi = 10 pixels per mm.
    let png = |bearing: f64, name: &str| {
        cartography::export_scene(
            &scene(bearing),
            Default::default(),
            &ExportRequest { format: ExportFormat::Png, dpi: Some(254.0), quality: None, transparent: false },
            &d,
            name,
        )
        .unwrap()
        .path
    };
    let north = png(0.0, "north");
    let south = png(180.0, "south");
    // The arrow: filled on its right half when north is up; turned half a turn, the filled half
    // is on the left.
    let (nl, nr) = (ink(&north, 10.0, 76.0, 14.0, 6.0, 15.0), ink(&north, 10.0, 82.0, 14.0, 6.0, 15.0));
    let (sl, sr) = (ink(&south, 10.0, 76.0, 14.0, 6.0, 15.0), ink(&south, 10.0, 82.0, 14.0, 6.0, 15.0));
    assert!(nl + nr > 500, "north arrow drawn: {nl} + {nr}");
    assert!(nr > nl * 2, "north up: filled half on the right ({nl} left, {nr} right)");
    assert!(sl > sr * 2, "rotated half a turn: filled half on the left ({sl} left, {sr} right)");
    // The annotation: framed box with its text, and a leader line ending in a dot on the place.
    let inside = ink(&north, 10.0, 15.3, 15.3, 29.4, 7.4);
    assert!(inside > 100, "annotation text drawn: {inside}");
    let top_edge = ink(&north, 10.0, 16.0, 14.95, 28.0, 0.15);
    assert!(top_edge > 200, "annotation frame drawn: {top_edge}");
    let (tx, ty) = scene(0.0).to_page(target[0], target[1]);
    let dot = ink(&north, 10.0, tx - 0.5, ty - 0.5, 1.0, 1.0);
    assert!(dot > 50, "leader dot at the place ({tx:.1}, {ty:.1} mm): {dot}");
    // Halfway along the leader (box bottom centre to the place) is ink too.
    let (mx, my) = ((30.0 + tx) / 2.0, (23.0 + ty) / 2.0);
    assert!(ink(&north, 10.0, mx - 0.6, my - 0.6, 1.2, 1.2) > 0, "leader line at ({mx:.1}, {my:.1}) mm");
}

fn dataset() -> Option<solvor_gis_engine::dataset::DataSet> {
    let root = solvor_gis_engine::dataset::dev_dataset_root(&root(), "solvor-delft")?;
    Some(solvor_gis_engine::dataset::DataSet::open(root, false).ok()?.0)
}

fn print_doc(layout_scale: f64, bearing: f64) -> Value {
    json!({
        "id": "p", "schemaVersion": 5, "name": "Print test", "createdAt": "2026-11-22T00:00:00Z", "basemap": "street",
        "views": [{"id": "main", "center": [4.3571, 52.0116], "zoom": 15}], "bookmarks": [],
        "layerTree": [{"kind": "layer", "id": "bld", "name": "Buildings", "visible": true, "opacity": 1,
            "source": {"datasetLogicalId": "osm.buildings"},
            "style": {"renderer": {"type": "categorized", "field": "class",
                "categories": [{"value": "house", "label": "House", "color": "#e41a1c"}, {"value": "apartments", "label": "Apartments", "color": "#377eb8"}],
                "otherColor": "#999999"},
                "label": {"expression": "{name}", "sizePt": 8}}}],
        "layouts": [{"id": "a3", "name": "Delft centre", "page": {"preset": "A3", "orientation": "landscape", "widthMm": 420, "heightMm": 297},
            "map": {"center": [4.3571, 52.0116], "scale": layout_scale, "bearing": bearing, "margins": [25, 10, 15, 10]},
            "elements": [
                {"id": "t", "type": "title", "anchor": "topLeft", "xMm": 10, "yMm": 6, "wMm": 300, "hMm": 14, "sizePt": 20},
                {"id": "l", "type": "legend", "anchor": "topRight", "xMm": 14, "yMm": 30, "wMm": 60, "hMm": 50},
                {"id": "n", "type": "northArrow", "anchor": "topRight", "xMm": 14, "yMm": 84, "wMm": 12, "hMm": 18},
                {"id": "s", "type": "scaleBar", "anchor": "bottomLeft", "xMm": 14, "yMm": 20, "wMm": 60, "hMm": 8},
                {"id": "a", "type": "attribution", "anchor": "bottomLeft", "xMm": 10, "yMm": 4, "wMm": 400, "hMm": 8},
                {"id": "x", "type": "annotation", "anchor": "topLeft", "xMm": 30, "yMm": 40, "wMm": 40, "hMm": 10, "text": "Markt", "lon": 4.3585, "lat": 52.0115}
            ]}]
    })
}

#[test]
fn scene_exports_to_every_format() {
    let Some(ds) = dataset() else {
        eprintln!("SKIP: no data set build");
        return;
    };
    let d = scratch("export");
    let store = solvor_workspace_data::store::gpkg::GpkgStore::open(d.join("store.gpkg")).unwrap();
    let blobs = solvor_workspace_data::blobs::Blobs::new(d.join("blobs"));
    let doc = print_doc(5000.0, 0.0);
    let inputs = PrintInputs {
        doc: &doc,
        layout_id: "a3",
        dataset: Some(&ds),
        store: &store,
        blobs: &blobs,
        work: &d.join("work"),
        image_dpi: 150.0,
        project_revision: 7,
        basemap_image: None,
    };
    let (scene, info) = build_scene(&inputs).unwrap();
    assert!(info.features > 1000, "{info:?}");
    assert!(info.attribution.iter().any(|a| a.contains("OpenStreetMap")));
    // Same document, same scene digest.
    let (again, _) = build_scene(&inputs).unwrap();
    assert_eq!(scene.digest, again.digest);
    // 1:5000 at the frame centre: 400 mm of frame = 2000 m on the ground.
    let ground = scene.ground_m_per_mm() * scene.frame.w_mm;
    assert!((ground - 2000.0).abs() < 1e-6, "{ground}");
    let out = d.join("out");
    // The preview places exactly the labels every export places (resolution-independent metrics).
    let (_, preview) = cartography::preview_png(&scene, 40.0, &d).unwrap();
    for f in
        [ExportFormat::Pdf, ExportFormat::Svg, ExportFormat::Png, ExportFormat::Jpeg, ExportFormat::Geotiff]
    {
        let r = cartography::export_scene(
            &scene,
            info.clone(),
            &ExportRequest { format: f, dpi: Some(100.0), quality: Some(85), transparent: false },
            &out,
            "delft",
        )
        .unwrap();
        assert!(r.path.exists() && r.bytes > 1000, "{f:?}");
        assert!(r.report.labels_placed > 10, "{f:?} {:?}", r.report);
        assert_eq!(
            (r.report.labels_placed, r.report.labels_skipped),
            (preview.labels_placed, preview.labels_skipped),
            "{f:?}"
        );
        match f {
            ExportFormat::Png | ExportFormat::Jpeg => {
                assert_eq!((r.width, r.height), (Some(1654), Some(1169)))
            }
            ExportFormat::Geotiff => {
                // Frame only: 400 × 257 mm at 100 dpi, EPSG:3857, extent = the frame.
                assert_eq!((r.width, r.height), (Some(1575), Some(1012)));
                let gt = r.geotransform.unwrap();
                let ext_w = gt[1] * 1575.0;
                assert!((ext_w - 400.0 * scene.mpp_mm).abs() < 1e-6);
                assert_eq!(r.validated["epsg"], 3857);
                assert_eq!(r.validated["bands"], 4);
            }
            _ => {}
        }
        // No staged leftovers.
        assert!(
            std::fs::read_dir(&out)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().contains(".part-"))
        );
    }
    // Alpha: an opaque export covers every pixel (whole-pixel page edges); a transparent PNG
    // keeps the empty page transparent.
    let alpha_min = |p: &std::path::Path| {
        let ds = gdal::Dataset::open(p).unwrap();
        let b = ds.rasterband(ds.raster_count()).unwrap();
        let (w, h) = ds.raster_size();
        b.read_as::<u8>((0, 0), (w, h), (w, h), None).unwrap().data().iter().copied().min().unwrap()
    };
    let opaque = cartography::export_scene(
        &scene,
        info.clone(),
        &ExportRequest { format: ExportFormat::Png, dpi: Some(75.0), quality: None, transparent: false },
        &out,
        "opaque",
    )
    .unwrap();
    assert_eq!(alpha_min(&opaque.path), 255);
    let clear = cartography::export_scene(
        &scene,
        info.clone(),
        &ExportRequest { format: ExportFormat::Png, dpi: Some(75.0), quality: None, transparent: true },
        &out,
        "clear",
    )
    .unwrap();
    assert_eq!(alpha_min(&clear.path), 0);
    // A second export with the same name does not overwrite the first.
    let again = cartography::export_scene(
        &scene,
        info.clone(),
        &ExportRequest { format: ExportFormat::Png, dpi: Some(75.0), quality: None, transparent: true },
        &out,
        "clear",
    )
    .unwrap();
    assert_eq!(again.file_name, "clear-2.png");
    assert!(clear.path.exists() && again.path.exists());
    // A rotated layout cannot be a georeferenced grid; the other formats rotate fine.
    let doc2 = print_doc(5000.0, 30.0);
    let inputs2 = PrintInputs { doc: &doc2, ..inputs };
    let (rot, info2) = build_scene(&inputs2).unwrap();
    assert!(
        cartography::export_scene(
            &rot,
            info2.clone(),
            &ExportRequest {
                format: ExportFormat::Geotiff,
                dpi: Some(50.0),
                quality: None,
                transparent: false
            },
            &out,
            "rot"
        )
        .is_err()
    );
    cartography::export_scene(
        &rot,
        info2,
        &ExportRequest { format: ExportFormat::Pdf, dpi: None, quality: None, transparent: false },
        &out,
        "rot",
    )
    .unwrap();
}

#[test]
fn an_on_screen_basemap_replaces_the_installed_one() {
    use base64::Engine as _;
    let d = scratch("screen-basemap");
    let store = solvor_workspace_data::store::gpkg::GpkgStore::open(d.join("store.gpkg")).unwrap();
    let blobs = solvor_workspace_data::blobs::Blobs::new(d.join("blobs"));
    let doc = print_doc(5000.0, 0.0);
    // A 1×1 PNG.
    let png = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==").unwrap();
    let img = solvor_workspace_data::cartography::BasemapImage {
        png: format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&png)),
        bounds: [484_000.0, 6_797_000.0, 486_000.0, 6_799_000.0],
        attribution: Some("© Test provider".into()),
        name: None,
    };
    let ds = dataset();
    let inputs = PrintInputs {
        doc: &doc,
        layout_id: "a3",
        dataset: ds.as_ref(),
        store: &store,
        blobs: &blobs,
        work: &d.join("work"),
        image_dpi: 96.0,
        project_revision: 1,
        basemap_image: Some(&img),
    };
    let (scene, info) = build_scene(&inputs).unwrap();
    match scene.layers.first() {
        Some(solvor_print_export::map::SceneLayer::Image { name, bounds, .. }) => {
            assert_eq!(name, "basemap");
            assert_eq!(*bounds, img.bounds);
        }
        other => panic!("first layer is not the basemap image: {other:?}"),
    }
    assert!(info.attribution.iter().any(|a| a == "© Test provider"), "{:?}", info.attribution);
    assert!(!scene.layers.iter().any(|l| matches!(l, solvor_print_export::map::SceneLayer::Shapes { name, .. } if name.starts_with("basemap "))));
    let bad = solvor_workspace_data::cartography::BasemapImage { png: "bm90IGEgcG5n".into(), ..img.clone() };
    assert!(build_scene(&PrintInputs { basemap_image: Some(&bad), ..inputs }).is_err());
}
