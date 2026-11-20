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

/// The catalogue (stable order: overlay, joins and proximity, clustering and density).
pub fn catalogue() -> Value {
    let collapse = "collapse";
    let invalid = "invalid";
    json!([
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
    ])
}
