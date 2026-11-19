# 0016 — Web services: live layers, snapshots and refresh

**Status:** Accepted (Phase 2) · 2026-11-19

## Decision

Services are handled in `rust/workspace-data/src/services/`, which both the desktop and the
hosted API call. A service either becomes a **live layer** or a **snapshot**:

| Kind | Becomes | Notes |
| --- | --- | --- |
| XYZ raster tiles, XYZ vector tiles, TileJSON, PMTiles | live layer (`ServiceSource` in the project file) | The first tile or the archive header is fetched before the layer is accepted. An endpoint that answers HTML instead of images is refused with that reason |
| WMS 1.3.0 / 1.1.1 | live layer, tiled `GetMap` in EPSG:3857 | A layer that is not offered in Web Mercator is refused, and the message lists the CRSs it does offer. One `GetMap` is tried before the layer is accepted |
| WFS 2.0 / 1.1 | snapshot | GeoJSON output is required. GML-only services are refused readably for now. Paging uses `count`/`startIndex` with the server's `CountDefault`. Axis order for `urn:ogc:def:crs:EPSG::4326` is detected from the first page against the advertised bounds |
| OGC API – Features | snapshot | Follows `next` links. When a server rejects the limit, the limit is halved and the request retried |
| REST / JSON feed | snapshot | `preview` finds the item array and lon/lat (or GeoJSON) fields. The user confirms the mapping |
| STAC API | snapshot of item footprints | `POST /search` with bbox, datetime and limit, following `next` links (including POST bodies). The query is stored so a package can repeat it from packaged records |

A snapshot is an ordinary user dataset: it can be edited, filtered, exported and packaged.
Its `source` records the kind, URL, request, mapping and the refresh state.

### Refresh

* The refresh state (`RefreshState`) is kept apart from the data. It holds the mode (`manual`,
  `interval` in minutes, `daily` at a local time with its UTC offset), the last attempt,
  the last status (`updated`, `not_modified`, `failed`, `rate_limited`), the last error, the
  ETag / Last-Modified, and a digest of the last payload.
* A refresh sends `If-None-Match` / `If-Modified-Since`. A 304, or an identical payload digest,
  keeps the revision unchanged. Changed data replaces the features in **one edit transaction**,
  so the refresh is a new revision that can be undone like any other edit.
* **A failed refresh never removes data.** The last verified revision stays visible, and the
  layer shows the error together with the revision being shown.
* Refreshes are rate limited to one every 30 s per dataset (`MIN_REFRESH_SECONDS`).
  Scheduled refreshes run from the open workspace (`refresh-due` every 60 s) and are skipped
  offline.

### Network policy

All requests go through `net.rs`: a timeout, a size cap (512 MiB desktop, 256 MiB hosted), and
the user agent `SolvorGIS/0.1`. The hosted API refuses loopback, private, link-local and
metadata addresses after DNS resolution, as an SSRF guard. Development enables
`[services] allow_private_hosts` so the fixture server works. The desktop is a user's own
machine, so it may reach their local network. Offline (`SOLVOR_FORCE_OFFLINE` or no network),
service commands fail with "working offline: …". In the UI the service form is disabled and
says why.

Errors are classified for the client as `invalid_crs`, `unsupported_format`,
`upstream_unavailable` or `invalid_input`. Each comes with a sentence that names the service
and the problem, and an action where one exists.

## Why

Snapshots make WFS, OGC API, REST and STAC data behave like any other project data: it can be
edited, used offline, packaged, and gives the same results on desktop and hosted. The only
layers that stay live are imagery-like sources that are cheap to re-request and cannot be
edited anyway. Keeping refresh state apart from the data means a broken upstream can never
destroy the last good copy.

## Evidence

* `rust/workspace-data/tests/services.rs` runs against `tests/services/fixture_server.py` and
  covers every kind, axis swap, paging, ETag 304, changed data, the broken upstream, and
  refusals.
* The `tests/phase2/exit_gate.py` API sweep, and `phase2-web.spec.ts` *ING-02..05* in the
  hosted UI. See [phase2 evidence](../evidence/phase2/README.md).

## Revisit when

* GML-only WFS servers are needed: add a GDAL `WFS:` driver path for the snapshot instead of
  GeoJSON parsing.
* Feeds need refreshing while no workspace is open: move scheduling to a hosted worker
  (Phase 3 job backbone).
