---
layout: ../../layouts/Doc.astro
title: Features in detail
description: Every area of Solvor GIS - map workspace, data formats and services, editing, analysis, imagery, terrain, search and routing, population, cartography, print and publishing.
---

# Features in detail

## Map workspace

- 2D map with layers and nested groups, visibility and transparency.
- Basemaps: installed street, satellite and terrain; online street maps (OpenFreeMap, VersaTiles),
  Sentinel-2 cloudless and hillshade; your own basemaps from a style link, XYZ tiles, PMTiles or
  MBTiles files, or an image.
- Offline basemap areas.
- Bookmarks, coordinate cursor, scale bar, north arrow, measurement of distance, area, bearing and
  height.
- Identify, popups, highlighting; select by click, box, polygon, freehand, intersection,
  containment or distance.
- Split view with independent or linked panes. 3D terrain with building heights.

## Data

| Kind | Formats and services |
| --- | --- |
| Vector files | Shapefile, GeoJSON, GeoPackage, KML/KMZ, CSV and Excel (with coordinate columns), GeoParquet |
| Raster files | GeoTIFF, Cloud Optimized GeoTIFF (read by range), JPEG2000 |
| Services | WMS, WFS, OGC API Features, REST/JSON feeds with refresh, STAC catalogues, raster and vector tiles |

Import checks every file and reports malformed features and missing fields. It reads the bounds,
coordinate system, resolution and dates, and records each layer's source and lineage.

## Editing and query

Attribute table with paging and sorting, typed edits and bulk edits, a field calculator and new
fields. Drawing, reshaping, vertex editing, snapping, split, merge and move. Geometry validation and
repair. Undo and redo. Visual query builder, spatial and attribute filters. Reprojection with
transformation details.

## Analysis

| Group | Tools |
| --- | --- |
| Overlay | buffer, dissolve, clip, intersect, difference, polygon overlay |
| Joins and proximity | point in polygon, spatial join, attribute join, nearest neighbour, proximity, centroids |
| Clustering | DBSCAN, kernel density |
| Raster | calculator, reclassify, weighted overlay, zonal statistics, clip and mask, resample, mosaic |
| Imagery | spectral indices, cloud mask, land surface temperature, band composites, change, time series |
| Terrain and water | contours, slope, aspect, hillshade, fill depressions, flow direction and accumulation, watershed, streams |
| Places and population | drive-time areas, service areas, travel matrices, population in areas, population maps |

Tools run as jobs with progress, cancel and retry, in chains or batches. History and recipes replay
an analysis with the same inputs.

## Search, routing and population

Place, address and street search; *What's here?* and *What's nearby?*; coordinates in decimal
degrees, DMS and UTM. Directions for car, bike and walking with route profiles, best stop order,
drive-time and service areas, and travel matrices. WorldPop population at 100 m: totals, and age and
sex groups for installed regions.

## Cartography, charts and print

Single-symbol, categorized, graduated, choropleth, heatmap and rule-based styles; label expressions
and scale-dependent labels; legends that follow the style. Bar, line and histogram charts whose
selection filters the map. Print layouts in A4, A3 or custom sizes, exported as PDF, SVG, PNG,
JPEG and georeferenced GeoTIFF.

## Publishing and the web app

Publish a read-only web map with a link, and unpublish it at any time. The web app opens the same
projects in a browser; see [Try online](/try/).
