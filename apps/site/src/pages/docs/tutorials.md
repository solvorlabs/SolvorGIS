---
layout: ../../layouts/Doc.astro
title: Tutorials
description: Step-by-step tutorials for Solvor GIS - directions and drive-time areas with population, a vegetation index from satellite images, terrain and water, and a print layout.
---

# Tutorials

Each tutorial works offline with the built-in example project, unless it says otherwise.

## Directions and who lives nearby

1. Search (Ctrl+K) for **Stadhuis Delft** and choose *Directions to Stadhuis Delft*.
2. In **Directions**, set the start: type a place, paste coordinates, or right-click the map and
   choose *Directions from here*.
3. Choose car, bike or walking, then **Route**. The route, distance and time appear. Add stops, and
   **Optimise order** finds the best sequence.
4. Under **Reachable area**, enter `5, 10` minutes and choose **Find reachable area**. Each area
   shows how many people live in it (WorldPop).

![Directions and a reachable area with population](/screens/directions.webp)

## A vegetation index from two satellite dates

You need two Sentinel-2 scenes of the same place. Online, use **Imagery → Search** for your view;
offline, add files you downloaded earlier with **Add Data**.

1. Click each scene in the layer list and choose a **band preset** (true colour, false colour) to
   look at it.
2. **Analyze → Cloud mask**, then **Analyze → Spectral index → NDVI** for each date.
3. **Analyze → Change between dates** with the two NDVI layers gives where vegetation grew or
   declined. Clouds in either date show as gaps, not change.
4. **Compare** puts the two dates side by side with linked panes.

## Terrain and water

1. In **Terrain**, choose the elevation source. Outside an installed region, use **Get elevation
   for this view**.
2. **Analyze → Slope**, **Hillshade** or **Contours** make new layers.
3. For drainage: **Fill depressions → Flow direction → Flow accumulation → Stream network**, or
   **Watershed** from a point.
4. Draw a line in **Terrain → Elevation profile** to see heights along it. **3D view** tilts the map
   with terrain and building heights.

## A print layout

1. Open **Print** and choose A4 or A3, portrait or landscape.
2. Set the scale and move the map frame. Add a title, legend, north arrow, scale bar, notes and
   attribution.
3. **Export** as PDF or SVG (vector), PNG or JPEG (at a chosen DPI), or GeoTIFF (georeferenced).
   The preview is drawn from exactly what will be exported.

## Work in a new area (online)

1. Start a **New blank project** and search for a place to start there, or pan the map anywhere.
2. **Browse Data → Data for this area** lists layers for the view (roads, buildings, water…) from
   free online sources. Each download shows its progress and can be cancelled.
3. The layers are saved in the project and work offline afterwards. For a whole city or country,
   install a [region pack](/docs/offline/) instead.
