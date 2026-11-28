# Working offline (desktop)

Solvor GIS works with no network once the data you need is on the computer. Nothing falls back to
the internet without telling you. When something needs a connection, the app says so and keeps
your work as it is.

## On first launch

The installer includes a small example region: Delft, the Netherlands. It has a street map,
satellite image, elevation, buildings, roads, places, a search index, a routing network and
population. **Open the example project** works with no network and no account.

## Getting a region onto the computer

1. **Install a region pack** (`.sgispack`), from a USB stick, a shared folder or a download made
   elsewhere: **Offline → Package file → Import .sgispack…**. The pack is verified file by file, then
   opens as a new project. Inside it you have a map, search, directions, drive-time areas,
   population, elevation and imagery for that region, all offline. Region packs for any area are
   built with `pipelines/public-data/make_region.py` and `pack_region.py` (see `docs/setup.md`).
2. **Save an offline package of your own project** (**Offline → Build from this device**). Choose
   the area and zoom levels; the size is estimated before anything is written. With a connection
   you can include the online basemap for the area.
3. **Download an offline basemap area** (Basemaps → Offline areas) for the street, satellite or
   terrain map of an area.

## Tools

The routing engine ships with the app. **Offline → Tools → Install a tool pack…** installs a
signed `.sgistool` from local media to update or repair it. The signature and every file are
checked first, and the previous version is kept.

## What needs a connection

- Online basemaps, search and directions outside your installed regions, and "Data for this area"
  in Browse Data. Layers you download this way are saved in the project and work offline afterwards.
- New satellite scenes, weather records and refreshes of live web services. The last downloaded
  copy stays usable, with its date shown.
- Publishing a public web map. Desktop can save a ready-to-publish snapshot while offline
  (**Share → Save snapshot**) to publish when you reconnect.
- Checking for app updates.

## When something is missing

If a project needs data that isn't on this computer, the affected layers say so in the layer list
and Layer details. A tool that needs a missing region, elevation model or routing network tells you
which one, and how to get it (a region pack or a download). Your project is never changed or
emptied because data is missing.
