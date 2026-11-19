//! ING-01..04: one real sample per driver into the desktop GeoPackage store, compared with the
//! fixture manifest's expected values.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use solvor_workspace_data::{
    blobs::Blobs,
    expr,
    import::{ImportOptions, NeedsCrs, import},
    model::DatasetKind,
    probe::probe,
    store::{FeatureStore, PageRequest, gpkg::GpkgStore},
};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

struct Env {
    store: GpkgStore,
    blobs: Blobs,
    scratch: PathBuf,
}

fn env(tag: &str) -> Env {
    let dir = std::env::temp_dir().join(format!("solvor-ingest-{tag}-{}", ulid::Ulid::generate()));
    std::fs::create_dir_all(&dir).unwrap();
    Env { store: GpkgStore::open(dir.join("data.gpkg")).unwrap(), blobs: Blobs::new(dir.join("blobs")), scratch: dir.join("scratch") }
}

fn import_first(e: &Env, path: &Path, mut opts: ImportOptions) -> solvor_workspace_data::import::ImportResult {
    let report = probe(path, &e.scratch).unwrap_or_else(|err| panic!("probe {}: {err:#}", path.display()));
    if opts.key.is_empty() {
        opts.key = report.layers.first().map(|l| l.key.clone()).or_else(|| report.rasters.first().map(|r| r.key.clone())).unwrap();
    }
    import(&e.store, &e.blobs, &opts, true).unwrap_or_else(|err| panic!("import {}: {err:#}", path.display()))
}

#[test]
fn geojson_gpkg_shapefile_kml_kmz() {
    let e = env("vector");
    let gj = import_first(&e, &fixtures().join("small/vector/geometry_cases.geojson"), ImportOptions::default());
    assert_eq!(gj.dataset.feature_count, 13);
    assert_eq!(gj.dataset.epsg, Some(4326));
    // The invalid geometries are kept and reported, not dropped.
    assert!(gj.issues.iter().filter(|i| i.message.contains("invalid geometry")).count() >= 3, "{:?}", gj.issues);

    let rd = import_first(&e, &fixtures().join("small/vector/geometry_cases_rd.gpkg"), ImportOptions::default());
    assert_eq!((rd.dataset.feature_count, rd.dataset.epsg), (11, Some(28992)));

    let report = probe(&fixtures().join("small/vector/delft.gpkg"), &e.scratch).unwrap();
    let counts: Vec<(String, Option<u64>)> = report.layers.iter().map(|l| (l.layer.clone(), l.feature_count)).collect();
    assert!(counts.contains(&("roads".into(), Some(1570))) && counts.contains(&("buildings".into(), Some(5813))), "{counts:?}");

    let shp = import_first(&e, &fixtures().join("small/vector/ne_110m_admin_0_countries.zip"), ImportOptions::default());
    assert_eq!(shp.dataset.feature_count, 177);
    let fiji = e
        .store
        .page(&shp.dataset, &PageRequest {
            filter_sql: Some(expr::to_sql(&expr::parse_checked("NAME = 'Fiji'", &shp.dataset.fields).unwrap(), expr::Dialect::Sqlite, &shp.dataset.fields).unwrap()),
            limit: 5,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(fiji.rows.len(), 1);

    for kml in ["places.kml", "places.kmz"] {
        let k = import_first(&e, &fixtures().join("small/vector").join(kml), ImportOptions::default());
        assert_eq!(k.dataset.feature_count, 4, "{kml}");
        assert_eq!(k.dataset.geometry_type, "Geometry", "{kml}: mixed points, line and polygon");
    }
}

#[test]
fn csv_and_xlsx_coordinate_mapping() {
    let e = env("tabular");
    for f in ["coordinates.csv", "coordinates.xlsx"] {
        let r = import_first(&e, &fixtures().join("small/table").join(f), ImportOptions::default());
        assert_eq!(r.read, 5, "{f}");
        assert_eq!(r.imported, 4, "{f}: one row has no valid coordinate");
        assert_eq!(r.issues.iter().filter(|i| i.severity == "error").map(|i| i.row).collect::<Vec<_>>(), vec![Some(5)], "{f}");
        assert_eq!(r.dataset.epsg, Some(4326));
        let lin = &r.dataset.lineage[0].detail;
        assert_eq!(lin["mapping"]["x"], json!("longitude"), "{f}");
        assert_eq!(lin["crsMethod"], json!("assumed from longitude/latitude columns"));
    }
}

#[test]
fn shapefile_without_prj_needs_a_crs_and_missing_dbf_is_rejected() {
    let e = env("shp");
    // Write a Shapefile without .prj, then remove .dbf from a copy.
    let dir = e.scratch.join("shp");
    std::fs::create_dir_all(&dir).unwrap();
    let src = gdal::Dataset::open(fixtures().join("small/vector/geometry_cases_rd.gpkg")).unwrap();
    let out = dir.join("cases.shp");
    let drv = gdal::DriverManager::get_driver_by_name("ESRI Shapefile").unwrap();
    let mut dst = drv.create_vector_only(&out).unwrap();
    {
        use gdal::vector::LayerAccess;
        let mut l = src.layer(0).unwrap();
        let mut ol = dst.create_layer(gdal::vector::LayerOptions { name: "cases", ty: gdal::vector::OGRwkbGeometryType::wkbPolygon, ..Default::default() }).unwrap();
        for f in l.features() {
            if let Some(g) = f.geometry()
                && g.geometry_name() == "POLYGON"
            {
                ol.create_feature(g.clone()).unwrap();
            }
        }
    }
    drop(dst);
    let _ = std::fs::remove_file(dir.join("cases.prj"));
    let report = probe(&out, &e.scratch).unwrap();
    assert!(report.issues.iter().any(|i| i.message.contains("no .prj")));
    let err = import(&e.store, &e.blobs, &ImportOptions { key: report.layers[0].key.clone(), ..Default::default() }, true).unwrap_err();
    assert!(err.downcast_ref::<NeedsCrs>().is_some(), "{err:#}");
    let ok = import(&e.store, &e.blobs, &ImportOptions { key: report.layers[0].key.clone(), crs: Some("EPSG:28992".into()), ..Default::default() }, true).unwrap();
    assert_eq!(ok.dataset.epsg, Some(28992));
    assert_eq!(ok.dataset.lineage[0].detail["crsMethod"], json!("chosen"));
    std::fs::remove_file(dir.join("cases.dbf")).unwrap();
    let err = probe(&out, &e.scratch).unwrap_err();
    assert!(format!("{err:#}").contains("missing .dbf"), "{err:#}");
    // No half-imported tables were left behind.
    assert_eq!(e.store.list().unwrap().len(), 1);
}

#[test]
fn geotiff_jpeg2000_cog_and_parquet() {
    let e = env("raster");
    let s2 = import_first(&e, &fixtures().join("small/raster/s2_firenze_2025-06-13.tif"), ImportOptions::default());
    let r = s2.dataset.raster.as_ref().unwrap();
    assert_eq!((s2.dataset.kind, r.width, r.height, r.bands, s2.dataset.epsg), (DatasetKind::Raster, 288, 231, 5, Some(32632)));
    // Pixel values survive conversion to COG.
    let cog = gdal::Dataset::open(e.blobs.path(&r.sha256).unwrap()).unwrap();
    let px: Vec<u16> = (1..=4).map(|b| cog.rasterband(b).unwrap().read_as::<u16>((100, 100), (1, 1), (1, 1), None).unwrap().data()[0]).collect();
    assert_eq!(px, vec![1809, 2046, 2222, 2662]);

    let nd = import_first(&e, &fixtures().join("small/raster/nodata_scale_offset.tif"), ImportOptions::default());
    assert!(nd.dataset.raster.as_ref().unwrap().nodata.is_some(), "NoData preserved");

    let big = fixtures().join("large/data");
    if big.join("T31UET_20250404T104641_B01.jp2").exists() {
        let jp2 = import_first(&e, &big.join("T31UET_20250404T104641_B01.jp2"), ImportOptions::default());
        assert_eq!(jp2.dataset.epsg, Some(32631));
        assert_eq!(jp2.dataset.lineage[0].detail["driver"], json!("JP2OpenJPEG"));
        let dem = import_first(&e, &big.join("Copernicus_DSM_COG_10_N43_00_E011_00_DEM.tif"), ImportOptions::default());
        assert_eq!(dem.dataset.lineage[0].detail["convertedTo"], json!("COG (copied unchanged)"));
    }

    let pq = fixtures().join("small/vector/overture_buildings_delft.parquet");
    let all = import_first(&e, &pq, ImportOptions::default());
    assert_eq!(all.dataset.feature_count, 5860);
    // AOI-filtered import (a small box in Delft centre) reads only matching row groups/features.
    let aoi = import_first(&e, &pq, ImportOptions { aoi: Some([4.355, 52.010, 4.360, 52.013]), ..Default::default() });
    assert!(aoi.dataset.feature_count > 0 && aoi.dataset.feature_count < 5860, "{}", aoi.dataset.feature_count);
    assert_eq!(aoi.dataset.lineage[0].detail["aoi"], json!([4.355, 52.010, 4.360, 52.013]));
}

#[test]
fn bad_files_fail_independently_with_readable_errors() {
    let e = env("bad");
    let bad = e.scratch.join("broken.geojson");
    std::fs::create_dir_all(&e.scratch).unwrap();
    std::fs::write(&bad, "{\"type\": \"FeatureCollection\", \"features\": [").unwrap();
    let err = probe(&bad, &e.scratch).unwrap_err();
    assert!(format!("{err:#}").contains("broken.geojson"), "{err:#}");
    let txt = e.scratch.join("notes.txt");
    std::fs::write(&txt, "hello").unwrap();
    assert!(probe(&txt, &e.scratch).is_err());
    // A good file in the same batch still imports.
    let ok = import_first(&e, &fixtures().join("small/vector/places.kml"), ImportOptions::default());
    assert_eq!(ok.dataset.feature_count, 4);
    let _: Value = serde_json::to_value(&ok.dataset).unwrap();
}
