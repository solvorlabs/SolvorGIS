//! Tool catalogue: what each tool needs, for generated forms in the UI.

use serde_json::{Value, json};

fn input(name: &str, label: &str, geometry: &str) -> Value {
    json!({"name": name, "label": label, "geometry": geometry})
}

fn num(name: &str, label: &str, unit: &str, default: Value) -> Value {
    json!({"name": name, "label": label, "type": "number", "unit": unit, "default": default})
}

fn select(name: &str, label: &str, options: &[(&str, &str)], default: Option<&str>) -> Value {
    json!({"name": name, "label": label, "type": "select",
           "options": options.iter().map(|(v, l)| json!({"value": v, "label": l})).collect::<Vec<_>>(),
           "default": default})
}

fn modes() -> Value {
    select("mode", "Travel mode", &[("car", "Car"), ("walk", "Walk"), ("bike", "Bicycle")], Some("car"))
}

fn objectives() -> Value {
    select(
        "objective",
        "Optimise for",
        &[("fastest", "Fastest (static travel time)"), ("shortest", "Shortest distance")],
        Some("fastest"),
    )
}

/// The catalogue (stable order: overlay, joins and proximity, clustering and density, imagery,
/// raster).
pub fn catalogue() -> Value {
    let collapse = "collapse";
    let invalid = "invalid";
    let vector = json!([
        {"tool": "buffer", "group": "Overlay", "title": "Buffer", "description": "Areas within a distance of each feature (metres).",
         "inputs": [input("input", "Layer", "any")],
         "params": [num("distanceM", "Distance", "m", json!(100)), num("segments", "Segments per quarter circle", "", json!(8)),
                    json!({"name": "dissolve", "label": "Merge overlapping buffers", "type": "boolean", "default": false})],
         "options": [invalid]},
        {"tool": "dissolve", "group": "Overlay", "title": "Dissolve", "description": "Merge features that share field values, with summaries.",
         "inputs": [input("input", "Layer", "any")],
         "params": [json!({"name": "by", "label": "Group by fields", "type": "fields", "of": "input"}),
                    json!({"name": "aggregates", "label": "Summaries", "type": "aggregates", "of": "input"})],
         "options": [invalid]},
        {"tool": "clip", "group": "Overlay", "title": "Clip", "description": "Keep the parts of features inside the clip polygons.",
         "inputs": [input("input", "Layer to clip", "any"), input("clip", "Clip polygons", "polygon")],
         "params": [], "options": [invalid, collapse]},
        {"tool": "intersection", "group": "Overlay", "title": "Intersect", "description": "Overlapping parts of two layers, with both attribute sets.",
         "inputs": [input("input", "Layer", "any"), input("overlay", "Overlay layer", "any")],
         "params": [], "options": [invalid, collapse, "prefix"]},
        {"tool": "difference", "group": "Overlay", "title": "Difference", "description": "Parts of features not covered by the overlay layer.",
         "inputs": [input("input", "Layer", "any"), input("overlay", "Erase with", "polygon")],
         "params": [], "options": [invalid, collapse]},
        {"tool": "overlay", "group": "Overlay", "title": "Polygon overlay", "description": "Union, identity or symmetric difference of two polygon layers.",
         "inputs": [input("input", "Layer", "polygon"), input("overlay", "Overlay layer", "polygon")],
         "params": [select("mode", "Mode", &[("union", "Union (all pieces)"), ("identity", "Identity (split the layer)"), ("symmetricDifference", "Symmetric difference")], Some("union"))],
         "options": [invalid, collapse, "prefix"]},
        {"tool": "pointInPolygon", "group": "Joins", "title": "Point in polygon", "description": "Which polygon each point falls in, or points per polygon.",
         "inputs": [input("points", "Points", "point"), input("polygons", "Polygons", "polygon")],
         "params": [json!({"name": "summary", "label": "Count points per polygon instead", "type": "boolean", "default": false})],
         "options": [invalid, "boundary", "prefix"]},
        {"tool": "spatialJoin", "group": "Joins", "title": "Spatial join", "description": "Attributes of matching features by location.",
         "inputs": [input("target", "Target layer", "any"), input("join", "Join layer", "any")],
         "params": [select("predicate", "Match when the target…", &[("intersects", "intersects"), ("within", "is within"), ("contains", "contains"), ("dwithin", "is within a distance of")], Some("intersects")),
                    num("distanceM", "Distance (for 'within a distance')", "m", Value::Null),
                    select("cardinality", "Matches", &[("oneToOne", "One row per target (largest overlap / nearest)"), ("oneToMany", "One row per match"), ("summary", "Count and summarise matches")], None),
                    json!({"name": "keepUnmatched", "label": "Keep targets without a match", "type": "boolean", "default": true}),
                    json!({"name": "aggregates", "label": "Summaries (for 'count and summarise')", "type": "aggregates", "of": "join"})],
         "options": [invalid, "boundary", "prefix"]},
        {"tool": "attributeJoin", "group": "Joins", "title": "Attribute join", "description": "Attributes of rows with the same key value (NULL keys never match).",
         "inputs": [input("target", "Target layer", "any"), input("join", "Join table", "table")],
         "params": [json!({"name": "targetKey", "label": "Target key", "type": "field", "of": "target"}),
                    json!({"name": "joinKey", "label": "Join key", "type": "field", "of": "join"}),
                    json!({"name": "keepUnmatched", "label": "Keep targets without a match", "type": "boolean", "default": true})],
         "options": ["duplicates", "prefix"]},
        {"tool": "nearest", "group": "Proximity", "title": "Nearest neighbour", "description": "The k nearest features and their distance (geodesic between points).",
         "inputs": [input("input", "Layer", "any"), input("near", "Find nearest in", "any")],
         "params": [json!({"name": "k", "label": "Neighbours", "type": "integer", "default": 1}), num("maxDistanceM", "Search up to", "m", Value::Null)],
         "options": [invalid, "prefix"]},
        {"tool": "proximity", "group": "Proximity", "title": "Proximity", "description": "Count of features within a distance and the nearest distance.",
         "inputs": [input("input", "Layer", "any"), input("near", "Features to count", "any")],
         "params": [num("distanceM", "Distance", "m", json!(500))],
         "options": [invalid]},
        {"tool": "centroid", "group": "Proximity", "title": "Centroids", "description": "Centre point of each feature.",
         "inputs": [input("input", "Layer", "any")],
         "params": [json!({"name": "inside", "label": "Always inside the feature", "type": "boolean", "default": false})],
         "options": [invalid]},
        {"tool": "dbscan", "group": "Clustering", "title": "DBSCAN clusters", "description": "Density-based clusters; points without enough neighbours are noise (-1).",
         "inputs": [input("input", "Points", "point")],
         "params": [num("epsM", "Neighbourhood radius", "m", json!(100)), json!({"name": "minPoints", "label": "Minimum points", "type": "integer", "default": 5})],
         "options": [invalid]},
        {"tool": "kde", "group": "Clustering", "title": "Kernel density", "description": "Density surface in points (or weight) per km².",
         "inputs": [input("input", "Points", "point"), json!({"name": "mask", "label": "Mask polygons (optional)", "geometry": "polygon", "optional": true})],
         "params": [num("bandwidthM", "Bandwidth", "m", json!(500)), num("cellM", "Cell size", "m", json!(25)),
                    select("kernel", "Kernel", &[("quartic", "Quartic"), ("gaussian", "Gaussian")], Some("quartic")),
                    json!({"name": "weightField", "label": "Weight field (optional)", "type": "field", "of": "input", "optional": true})],
         "options": [invalid]},
    ]);
    let mut all = vector.as_array().cloned().unwrap_or_default();
    all.extend(raster_catalogue());
    Value::Array(all)
}

fn raster(name: &str, label: &str) -> Value {
    json!({"name": name, "label": label, "geometry": "raster"})
}

fn rasters(name: &str, label: &str, min: usize) -> Value {
    json!({"name": name, "label": label, "geometry": "raster", "list": true, "min": min})
}

const INDICES: &[(&str, &str)] = &[
    ("ndvi", "NDVI (vegetation)"),
    ("ndwi", "NDWI (open water, McFeeters)"),
    ("mndwi", "MNDWI (water, with SWIR)"),
    ("ndbi", "NDBI (built-up)"),
    ("ndmi", "NDMI (moisture)"),
    ("nbr", "NBR (burn ratio)"),
    ("savi", "SAVI (soil-adjusted vegetation)"),
    ("evi", "EVI (enhanced vegetation)"),
];

/// Raster, imagery and time-series tools (Phase 4).
fn raster_catalogue() -> Vec<Value> {
    let (rs, sc, invalid) = ("resampling", "scaling", "invalid");
    vec![
        json!({"tool": "index", "group": "Imagery", "title": "Spectral index", "description": "NDVI, NDWI and other indices from the sensor's bands, with the cloud mask from SCL or QA_PIXEL.",
         "inputs": [raster("input", "Scene"), {"name": "qa", "label": "Quality layer (if separate)", "geometry": "raster", "optional": true}],
         "params": [select("index", "Index", INDICES, Some("ndvi")),
                    {"name": "cloudMask", "label": "Mask clouds and shadows", "type": "boolean", "default": true},
                    select("sensor", "Sensor", &[("sentinel2", "Sentinel-2"), ("landsat", "Landsat 8/9"), ("generic", "Other (band names red, nir…)")], None)],
         "options": [sc, rs]}),
        json!({"tool": "cloudMask", "group": "Imagery", "title": "Cloud mask", "description": "Set cloud, shadow and cirrus pixels to NoData in every band (SCL or QA_PIXEL).",
         "inputs": [raster("input", "Scene"), {"name": "qa", "label": "Quality layer (if separate)", "geometry": "raster", "optional": true}],
         "params": [], "options": []}),
        json!({"tool": "surfaceTemperature", "group": "Imagery", "title": "Land surface temperature", "description": "Landsat Collection 2 surface temperature (ST_B10) with scale/offset and the QA_PIXEL mask.",
         "inputs": [raster("input", "Landsat scene"), {"name": "qa", "label": "QA_PIXEL layer (if separate)", "geometry": "raster", "optional": true}],
         "params": [select("units", "Units", &[("kelvin", "Kelvin"), ("celsius", "°C"), ("fahrenheit", "°F")], Some("celsius")),
                    {"name": "cloudMask", "label": "Mask clouds and shadows", "type": "boolean", "default": true}],
         "options": [sc]}),
        json!({"tool": "bands", "group": "Imagery", "title": "Band composite", "description": "Choose and order bands (e.g. B08,B04,B03 for false colour) into a new raster.",
         "inputs": [raster("input", "Raster")],
         "params": [{"name": "bands", "label": "Bands in order (names or numbers)", "type": "bands", "default": "B04,B03,B02"}],
         "options": []}),
        json!({"tool": "change", "group": "Imagery", "title": "Change between dates", "description": "Difference, ratio or percent change of two aligned rasters; cloud in one date is a gap, not a change.",
         "inputs": [raster("before", "Before"), raster("after", "After")],
         "params": [select("method", "Change", &[("difference", "After − before"), ("ratio", "After / before"), ("percent", "Percent change")], Some("difference")),
                    num("threshold", "Change threshold for classes (optional)", "", Value::Null)],
         "options": [rs]}),
        json!({"tool": "timeSeries", "group": "Imagery", "title": "Time series", "description": "Value at a point (or zone mean) for each dated raster; missing dates stay gaps.",
         "inputs": [rasters("inputs", "Dated rasters", 1), {"name": "zone", "label": "Zone (instead of a point)", "geometry": "polygon", "optional": true}],
         "params": [{"name": "at", "label": "Point", "type": "point"},
                    select("index", "Measure", &[("", "Band 1 value"), ("ndvi", "NDVI"), ("ndwi", "NDWI"), ("ndmi", "NDMI"), ("evi", "EVI")], Some("")),
                    {"name": "from", "label": "From (UTC date, optional)", "type": "text"},
                    {"name": "to", "label": "Until (exclusive, optional)", "type": "text"},
                    num("maxInvalid", "Gap when more than this fraction is invalid", "0–1", Value::Null)],
         "options": [sc]}),
        json!({"tool": "rasterCalc", "group": "Raster", "title": "Raster calculator", "description": "Expression over rasters a, b, …: e.g. (a.B08 - a.B04) / (a.B08 + a.B04). NoData and division by zero give NoData.",
         "inputs": [rasters("inputs", "Rasters (a, b, c…)", 1)],
         "params": [{"name": "expression", "label": "Expression", "type": "text", "default": "a * 1"},
                    {"name": "unit", "label": "Unit of the result (optional)", "type": "text"}],
         "options": [rs]}),
        json!({"tool": "reclassify", "group": "Raster", "title": "Reclassify", "description": "Class values from ranges (min ≤ value < max).",
         "inputs": [raster("input", "Raster")],
         "params": [{"name": "classes", "label": "Classes", "type": "classes", "default": [{"max": 0.2, "value": 1}, {"min": 0.2, "max": 0.5, "value": 2}, {"min": 0.5, "value": 3}]},
                    select("unmatched", "Values outside every class", &[("nodata", "NoData"), ("keep", "Keep the value")], Some("nodata"))],
         "options": []}),
        json!({"tool": "weightedOverlay", "group": "Raster", "title": "Weighted overlay", "description": "Weighted sum of rasters; NoData in any input gives NoData.",
         "inputs": [rasters("inputs", "Rasters", 2)],
         "params": [{"name": "weights", "label": "Weights, in input order", "type": "numbers", "default": "0.5,0.5"},
                    {"name": "normalize", "label": "Divide by the sum of the weights", "type": "boolean", "default": false}],
         "options": [rs]}),
        json!({"tool": "zonal", "group": "Raster", "title": "Zonal statistics", "description": "Count, sum, mean, min and max of a raster per polygon. Use the fractional rule for counts such as population.",
         "inputs": [input("zones", "Zones", "polygon"), raster("raster", "Raster")],
         "params": [select("rule", "Pixels in a zone", &[("fractional", "Weighted by the covered part of each pixel (counts, population)"), ("centre", "Pixel centre inside"), ("allTouched", "Every touched pixel")], None)],
         "options": [invalid, "prefix"]}),
        json!({"tool": "clipRaster", "group": "Raster", "title": "Clip or mask raster", "description": "Cut a raster to polygons (pixel centres inside) or mask them; NoData stays NoData.",
         "inputs": [raster("input", "Raster"), {"name": "clip", "label": "Clip polygons", "geometry": "polygon", "optional": true}],
         "params": [{"name": "crop", "label": "Cut the extent to the polygons", "type": "boolean", "default": true},
                    {"name": "invert", "label": "Mask the inside instead", "type": "boolean", "default": false}],
         "options": [invalid]}),
        json!({"tool": "resample", "group": "Raster", "title": "Resample", "description": "New cell size or CRS with an explicit resampling method.",
         "inputs": [raster("input", "Raster")],
         "params": [num("cellSize", "Cell size", "CRS units", json!(20)),
                    {"name": "crs", "label": "New CRS (optional, e.g. EPSG:3035)", "type": "text"},
                    select("method", "Resampling", &[("nearest", "Nearest (classes)"), ("bilinear", "Bilinear"), ("cubic", "Cubic"), ("average", "Average"), ("mode", "Most common")], None)],
         "options": []}),
        json!({"tool": "contours", "group": "Terrain", "title": "Contours", "description": "Contour lines at a fixed interval, with elevations and lengths in metres.",
         "inputs": [raster("input", "DEM")],
         "params": [num("interval", "Interval", "DEM units", json!(10)), num("base", "Base level", "DEM units", json!(0))],
         "options": ["verticalUnits"]}),
        json!({"tool": "slope", "group": "Terrain", "title": "Slope", "description": "Steepness (Horn 3 × 3) in degrees or percent; edge and NoData-adjacent cells are NoData.",
         "inputs": [raster("input", "DEM")],
         "params": [select("units", "Units", &[("degrees", "Degrees"), ("percent", "Percent")], Some("degrees"))],
         "options": ["verticalUnits", rs]}),
        json!({"tool": "aspect", "group": "Terrain", "title": "Aspect", "description": "Direction the slope faces, 0–360° from north; flat cells are −1.",
         "inputs": [raster("input", "DEM")], "params": [], "options": ["verticalUnits", rs]}),
        json!({"tool": "hillshade", "group": "Terrain", "title": "Hillshade", "description": "Shaded relief from a sun direction and altitude.",
         "inputs": [raster("input", "DEM")],
         "params": [num("azimuth", "Sun azimuth", "° from north", json!(315)), num("altitude", "Sun altitude", "°", json!(45)), num("zFactor", "Vertical exaggeration", "×", json!(1))],
         "options": ["verticalUnits", rs]}),
        json!({"tool": "fillSinks", "group": "Hydrology", "title": "Fill depressions", "description": "Condition a DEM so every cell drains to the edge (Priority-Flood+ε).",
         "inputs": [raster("input", "DEM")], "params": [], "options": ["verticalUnits", rs]}),
        json!({"tool": "flowDirection", "group": "Hydrology", "title": "Flow direction (D8)", "description": "Steepest-descent direction per cell (1 = E … 128 = NE; 0 drains off the region).",
         "inputs": [raster("input", "DEM")], "params": [], "options": ["verticalUnits", rs]}),
        json!({"tool": "flowAccumulation", "group": "Hydrology", "title": "Flow accumulation", "description": "Upstream cells per cell, with a band flagging upstream areas the region edge may clip.",
         "inputs": [raster("input", "DEM")], "params": [], "options": ["verticalUnits", rs]}),
        json!({"tool": "watershed", "group": "Hydrology", "title": "Watershed", "description": "The basin draining to an outlet (snapped to the highest flow nearby).",
         "inputs": [raster("input", "DEM")],
         "params": [{"name": "outlet", "label": "Outlet", "type": "point"}, num("snapM", "Snap the outlet within", "m", json!(100))],
         "options": ["verticalUnits", rs]}),
        json!({"tool": "streams", "group": "Hydrology", "title": "Stream network", "description": "Streams where the upstream area exceeds a threshold, as links with Strahler order.",
         "inputs": [raster("input", "DEM")],
         "params": [{"name": "thresholdCells", "label": "Upstream cells to start a stream", "type": "integer", "default": 200}],
         "options": ["verticalUnits", rs]}),
        json!({"tool": "isochrone", "group": "Routing", "title": "Drive-time areas (isochrones)", "description": "Areas reachable within travel times or distances from one origin, on the packaged road graph. Contoured on a grid: an approximation, labelled as such.",
         "inputs": [],
         "params": [{"name": "origin", "label": "Origin", "type": "point"}, modes(), json!({"name": "contours", "label": "Contours (minutes, or km with 'by distance')", "type": "numbers", "default": [5, 10, 15]}),
                    json!({"name": "byDistance", "label": "By distance instead of time", "type": "boolean", "default": false})],
         "options": []}),
        json!({"tool": "serviceArea", "group": "Routing", "title": "Service area", "description": "Exact reachable roads within travel times or distances (edge expansion). Give a footprint buffer to get catchment polygons for population estimates.",
         "inputs": [],
         "params": [{"name": "origin", "label": "Origin", "type": "point"}, modes(), json!({"name": "contours", "label": "Contours (minutes, or km with 'by distance')", "type": "numbers", "default": [5, 10]}),
                    json!({"name": "byDistance", "label": "By distance instead of time", "type": "boolean", "default": false}),
                    num("footprintM", "Footprint buffer (empty: road lines only)", "m", Value::Null)],
         "options": []}),
        json!({"tool": "odMatrix", "group": "Routing", "title": "Origin–destination matrix", "description": "Travel time and distance from every origin to every destination (exact, up to 250 × 250 per job, in input order; unreachable cells are marked).",
         "inputs": [input("origins", "Origins", "any"), input("destinations", "Destinations", "any")],
         "params": [modes(), objectives(), json!({"name": "labelField", "label": "Name field (optional)", "type": "field", "of": "origins", "optional": true})],
         "options": []}),
        json!({"tool": "population", "group": "Population", "title": "Population in areas", "description": "Estimated residents inside each polygon (WorldPop; cells on an edge count with the share of their area inside). Works on buffers and service-area footprints.",
         "inputs": [input("zones", "Areas", "polygon")],
         "params": [json!({"name": "year", "label": "Year (empty: the product's default)", "type": "integer", "default": null}),
                    json!({"name": "fields", "label": "Fields (comma-separated: total, female, male, age_0_14, age_15_64, age_65_plus)", "type": "bands", "default": "total"})],
         "options": []}),
        json!({"tool": "populationMap", "group": "Population", "title": "Population map", "description": "WorldPop people per cell or per km² for a year and field, as a raster layer.",
         "inputs": [],
         "params": [json!({"name": "year", "label": "Year (empty: the product's default)", "type": "integer", "default": null}),
                    select("field", "Field", &[("total", "Total population"), ("female", "Female"), ("male", "Male"), ("age_0_14", "Age 0–14"), ("age_15_64", "Age 15–64"), ("age_65_plus", "Age 65 and over")], Some("total")),
                    select("style", "Style", &[("count", "People per cell"), ("density", "People per km²")], Some("count"))],
         "options": []}),
        json!({"tool": "mosaic", "group": "Raster", "title": "Mosaic", "description": "Join rasters on one grid; overlaps use the chosen rule.",
         "inputs": [rasters("inputs", "Rasters", 2)],
         "params": [select("method", "Where rasters overlap", &[("first", "First raster wins"), ("last", "Last raster wins"), ("min", "Minimum"), ("max", "Maximum"), ("mean", "Mean")], Some("first"))],
         "options": [rs]}),
    ]
}
