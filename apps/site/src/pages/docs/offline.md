---
layout: ../../layouts/Doc.astro
title: Working offline and region packs
description: Get a city or country onto the computer with region packs, choose the parts you need, and know what needs a connection.
---

# Working offline and region packs

Solvor GIS works without a network once the data you need is on the computer. When something does
need a connection, the app says so; it never silently goes online instead.

## What a region pack is

A **region pack** (`.sgispack`) makes an area fully offline. It is signed, and every file is
checked when you install it. A complete pack has these parts:

| Part | What it gives you |
| --- | --- |
| Base | labels, icons, the small-scale overview map, a starter project (always included) |
| Map | roads, water, land use, places, boundaries, railways, waterways, shops and amenities |
| Buildings | building footprints with type, levels, height and address |
| Search | places, addresses and streets, and *What's here?* |
| Routing | directions, best stop order, drive-time areas and travel matrices for car, bike and walking |
| Population | people per 100 m cell; total, and by age and sex where available |
| Imagery | a satellite image of the main area |
| Elevation | heights, hillshade, profiles and the terrain and water tools |

The example region (Delft) ships with the app. More packs are on the
[download page](/download/#regions).

## Three ways to install a region

### 1. From a file (works on computers that are never online)

1. Download the `.sgispack` from [gis.solvor.co.in/download](/download/#regions), on any computer.
2. Carry it over if needed (a USB stick or a shared folder).
3. In Solvor GIS: **Offline → Package file → Import .sgispack…**

The pack is verified, then opens as a new project.

### 2. Download a region in the app *(coming soon)*

**Offline → Download a region** will list the regions published on gis.solvor.co.in with their
sizes. Tick the parts you want, for example Map, Search and Routing but not Buildings. The download
resumes if interrupted and only downloads what isn't on the computer yet. You can add parts later
from the same place.

### 3. Install from a link

**Offline → Install from link** takes a package link from a Solvor GIS server. It resumes interrupted
downloads and reuses files that are already on the computer. Region links from gis.solvor.co.in will
work here once in-app region downloads arrive.

## Choosing parts to save space

Buildings are usually the largest part of a country pack, often 35–50 %. If you only need
directions and search, leave Buildings and Imagery out. Packs are compressed for download; a
country with every part is a few gigabytes.

## Your own offline package

**Offline → Build from this device** saves your current project and its area as a package, with the
layers you added. With a connection it can include the street, satellite or terrain basemap for the
area. Use this to take your work to another computer.

## Updating or repairing the routing engine

The routing engine ships with the app. **Offline → Tools → Install a tool pack…** installs a signed
`.sgistool` from a file to update or repair it. The previous version is kept.

## What needs a connection

- Basemaps, search, directions and data for areas without an installed region. Layers you download
  are saved in the project and work offline afterwards.
- New satellite scenes, weather records and refreshing live web services. The last copy stays
  usable, with its date shown.
- Publishing a web map. While offline you can save a snapshot to publish later.
- Checking for updates.

## When something is missing

If a project needs data that isn't on this computer, the affected layers say so. Tools tell you which
region or part to add. Your project is never changed or emptied because data is missing.
