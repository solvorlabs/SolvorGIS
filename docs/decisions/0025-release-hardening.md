# 0025 — Release hardening (Phase 8)

**Status:** Accepted, with open items listed under Consequences · 2026-11-27

## Context

Phase 8 finishes the first release:
- reproducible, signed installers;
- a production-like hosted setup with backup, restore and alerting;
- the browser and accessibility matrix;
- the offline walkthrough on an installed app;
- failure tests;
- the performance budgets;
- an item-by-item acceptance record for all 181 capabilities.

The owner limited this release to Windows (Linux and macOS are not tested). A trusted
code-signing certificate and a cloud account are pending, so signing uses the test certificate and
staging runs on the reference machine.

## Decisions

1. **Windows-only release.** Windows 11 x64 is the supported desktop platform. Linux and macOS are
   listed as not supported in this release ([platform support](../release/platform-support.md)).
   The web app is supported on Chromium (Edge, Chrome), WebKit (Safari) and phones. Firefox is
   untested for now (its test build would not start on the reference machine).
2. **Acceptance record generated from the matrix.** `tests/phase8/traceability.py` reads the
   traceability matrix, checks that each case has proof in a passing gate, and requires one named
   assertion per capability (`docs/release/feature-evidence.json`). Every pointer (a file and an
   exact string in it) is verified mechanically. The output is `docs/release/acceptance.md`. Seven
   capabilities had no assertion of their own, so tests were added for them:
   - single-symbol rendering (shared map/print case);
   - heatmap styling;
   - scale-dependent labels;
   - drag-and-drop import;
   - the visual query builder;
   - the true colour composite;
   - map annotation and the north arrow in print.
3. **Region packs for any area.** `make_region.py` resolves a region's inputs from its bounding box:
   - the smallest Geofabrik extract (dated);
   - a low-cloud Sentinel-2 scene;
   - the DEM tiles;
   - the WorldPop countries.

   `build_dataset.py --pin` builds and signs it, and `pack_region.py` (with the `solvor-pack`
   binary) turns it into an installable `.sgispack` with a starter project. Large regions limit
   imagery and elevation to an area of interest. The OSM reader moved to interleaved two-pass
   reading, which gives identical counts on the Luxembourg check, so country extracts fit.
4. **Signed tool packs.** The routing worker ships in the installer and also as a signed
   `.sgistool`:
   - Ed25519 over the canonical manifest, with the public key built into the app;
   - every file's size and digest checked on install;
   - the previous version kept until the new one verifies.

   The app prefers a verified installed pack over the bundled worker, so routing can be updated or
   repaired offline.
5. **Signed updates, never automatic.** The Tauri updater (minisign key outside the repository,
   public key in `tauri.conf.json`) checks only when the person asks, and never in test sessions or
   with networking forced off. The release folder carries `latest.json` and the previous installer.
6. **Projects from a newer version open read-only.** The store and the hosted API flag a document
   whose schema is newer than the build (`newerSchema`). The UI opens it read-only with a notice,
   and every save over it is refused (`newer_version`). Migrations still keep a backup copy before
   rolling a document forward.
7. **Offline installer.** `package.py --offline-installer` bundles the WebView2 runtime installer for
   machines with neither WebView2 nor a connection.
8. **Production-like staging on one machine** (`scripts/staging.py`, `infra/staging/`):
   - its own PostgreSQL cluster and object store;
   - a schema owner that runs `solvor-web-api migrate`, and a service account with data rights
     only (no DDL on core tables; table creation allowed in `userdata` for per-dataset tables);
   - immutable versioned web builds;
   - a pinned Caddy edge with TLS, HSTS and CDN cache rules (public maps cacheable for 60 s, the
     revocation window);
   - a backup/restore drill verified by signing in to the restored service and reading the same
     vector and raster data back.
9. **Operational metrics and alerts.** `/api/v1/metrics` (Prometheus text, monitoring token only,
   404 without one) counts:
   - responses by class and errors by code;
   - upstream throttling and failed downloads;
   - queue depth and age, and stale job leases;
   - storage and database size.

   Alert thresholds are in `infra/staging/alerts.yml`, and the runbook is in
   `infra/staging/README.md`.
10. **Per-user quotas.** These cover active jobs, upload space and number of layers
    (`[quotas]`). A refusal says which limit was hit and how to free room (`quota_exceeded`).
11. **Outage behaviour.** A scripted upstream drives the shared network layer through:
    - 429 and 503;
    - 500, 403 and 404;
    - hangs and oversized bodies (announced or streamed);
    - truncated bodies, dropped connections and redirect loops;
    - redirects to private addresses for hosted fetches.

    Each case ends quickly in a readable message, and the messages for 503, truncation and resets
    were reworded.
12. **Budgets measured in the real app.** Start-up is timed by the app itself (`app_ready`). Memory
    is sampled by the app after the test debugger has detached (an attached debugger inflates it).
    Hosted first use runs in cold contexts under 50 Mbps / 50 ms network emulation. Long jobs run
    as ignored Rust benchmarks.

## Consequences

- The release gate (`pixi run python tests/phase8/exit_gate.py`) collects:
  - the acceptance record;
  - the browser matrix;
  - staging;
  - the walkthrough;
  - the budgets;
  - the outage and quota tests;
  - re-runs of gates 1 to 7.
- **Open items before a public release:**
  - a trusted code-signing certificate;
  - a cloud staging account;
  - an OS-level network block run of the walkthrough (administrator prompt);
  - Firefox (Visual C++ runtime on the reference machine);
  - real-device Safari/iOS;
  - the 5-person navigation test;
  - a screen-reader pass;
  - the **desktop memory budget**: about 715 MiB with the example project in 2D (budget 650), and
    about 1.6 GiB in 3D (budget 1.2 GiB), measured without a debugger. About 300 MiB of it is the
    WebView2 GPU process. A bounded tile cache brought only a small gain. Either deeper work (fewer
    resident sources, smaller textures) or a recorded change to the provisional budget is needed.
  - These are listed in [known gaps](../release/known-gaps.md).
