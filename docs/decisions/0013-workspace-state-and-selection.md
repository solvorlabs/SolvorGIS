# 0013 — Shared workspace, project file v2, and the hit-test / exact-selection split

**Status:** Accepted · 2026-11-19

## Shared workspace

`packages/workspace-ui` is the one map workspace for desktop and hosted web. A
`Transport` interface chooses where the work happens:

| | Desktop (`apps/desktop`) | Hosted (`apps/web`) |
| --- | --- | --- |
| Projects | Tauri commands → `project-store::LocalProjectStore` (SQLite per project, WAL, `synchronous=FULL`) | `/api/v1/projects` → PostgreSQL |
| Exact queries, elevation | Tauri commands → `gis-engine` in-process | `/api/v1/query`, `/api/v1/elevation` → the same `gis-engine` code |
| Data bytes | `http://solvor.localhost/data/…` (custom protocol, Range) | `/data/{id}/{version}/…` (Range, immutable) |
| Account | none: first launch opens the picker without sign-in | cookie session |

State lives in a zustand store per open project (`createWorkspace`). Only **durable user
intent** goes into the project document: layer tree, per-layer display, basemap, view,
bookmarks and the saved selection. Hover, open popups, panel layout and sketches stay
in memory. Display settings (`style`, `opacity`, `visible`) live on the layer node, never in
the catalogue source, so two layers can share one data set and look different.

**Autosave** runs 0.7 s after the last change and saves with `baseRevision`. A conflict
(`ConflictError`) stops autosave and shows a banner that offers to reload the project. The desktop flushes
on window close (`onCloseRequested`), and the web on `pagehide`.

## Project file v2 and migrations

`project.schema.json` is version 2. It adds nested groups, bookmarks, per-layer style and the
pinned data set reference. `project-v1.schema.json` stays so old files keep validating.
`project-store::migrate_document` rolls every older document forward on read, and the
hosted API uses the same code. Before the local store migrates a project file, it copies it
to `project.sqlite.bak-v<N>`. Every revision row stores a SHA-256 of the document. On open,
a revision that fails its hash or the schema check falls back to the newest good revision and
reports it. `tests/crash_recovery.rs` kills a writer mid-save 25 times; every reopen
yields a valid, hash-correct project.

## Hit-test vs exact selection

* **Viewport hit-testing** (identify, popup, hover, preselection) uses MapLibre
  `queryRenderedFeatures` on what is drawn. It is fast, approximate, and limited to
  rendered tiles and generalized geometry.
* **Exact selection** (click, box, polygon, freehand lasso, proximity; predicates
  intersects / within / dwithin) always sends a `FeatureQuery` (contract
  `feature-query.schema.json`) to `gis-engine`. The engine pre-filters with the GeoPackage
  R-tree, then evaluates the predicate with GEOS on the full-resolution geometry.
  Proximity is measured in metres in the local UTM zone. Self-intersecting lassos are
  repaired with `make_valid`. Results are capped at 10 000 IDs and flagged as `truncated`.
* Both sides use the same **stable feature ID**, so the highlight
  (feature-state `selected`) and the exact result always refer to the same features. The
  exit gate compares the IDs the UI selects with an independent engine query (oracle), and
  the desktop IDs with the hosted IDs (parity: identical).

## Why

One workspace removes behaviour drift between targets. Splitting hit-testing from selection
keeps the canvas responsive and makes selections reproducible. They do not depend on zoom,
tile generalization or what happens to be on screen.

## Revisit when

* editing (Phase 2) needs feature-level writes: the selection contract gains a revision field;
* data sets outgrow one GeoPackage per region (the query moves to tiled feature stores).
