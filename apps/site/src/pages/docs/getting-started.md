---
layout: ../../layouts/Doc.astro
title: Getting started
description: The Solvor GIS workspace in ten minutes, using the built-in example project.
---

# Getting started

This walk-through uses the built-in example project. It works without a connection.

## 1. Open the example project

On the start screen choose **Open the example project**. A map opens with buildings, roads,
water and places for a small city. A short tour points out where things are; you can take it again
from the **?** menu.

![The workspace with the example project](/screens/workspace.webp)

## 2. Find your way around

- **The map:** drag to pan, scroll to zoom, right-click for actions such as *What's here?*,
  *Directions from here* or *Copy coordinates*.
- **Layers** (left): show, hide, reorder and group layers. Click a layer's name for its details,
  style and source.
- **The top bar:** **Browse Data**, **Inspect**, **Analyze**, **Share**, **Add Data**, **Offline**,
  **Imagery**, **Terrain** and **Directions**. Alt+1 … Alt+0 opens them.
- **Search** (Ctrl+K): places, addresses, coordinates, layers and every action by name.

## 3. Identify and select

Click a building to see its attributes. Use the selection tools on the left edge of the map to
select by box, polygon or distance. **Inspect** lists what you selected; open the **attribute table**
from the layer's menu.

## 4. Add data

**Add Data** imports files (drag them onto the window), web services (WMS, WFS, OGC API, REST,
STAC) and data from a link. **Browse Data** lists the ready-made layers for the area on screen.

## 5. Run an analysis

Open **Analyze**, choose **Buffer**, pick *Roads and paths*, set 50 m and **Run**. The job shows its
progress; the result is added as a new layer and appears in the job list, where you can save it as a
recipe and run it again later.

## 6. Save, share and print

Projects save automatically. **Share** publishes a read-only web map (with a connection) or saves a
snapshot to publish later. **Print** creates a layout with title, legend, north arrow and scale bar,
and exports PDF, SVG, PNG, JPEG or GeoTIFF.

Next: [work offline with region packs](/docs/offline/), or follow the [tutorials](/docs/tutorials/).
