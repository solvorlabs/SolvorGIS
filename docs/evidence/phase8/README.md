# Phase 8 evidence: release hardening (Windows 11 x64)

Phase 8 covers all 181 capabilities and the non-functional release gates. Every result below comes
from a repeatable command, and its output is recorded next to this file. Run date: 2026-11-27, on
the reference machine. Decision: [0025](../../decisions/0025-release-hardening.md).

| Command | Writes |
| --- | --- |
| `pixi run exit-gate-phase8` | [exit-gate.json](exit-gate.json) |
| `pixi run python tests/phase8/traceability.py` | [acceptance.md](../../release/acceptance.md), [acceptance.json](../../release/acceptance.json) |
| `pixi run python scripts/staging.py all` | [staging.json](staging.json) |
| `pixi run python tests/phase8/walkthrough.py` | [walkthrough.json](walkthrough.json) |
| `pixi run python tests/phase8/budgets.py` | [budgets.json](budgets.json) |
| `pixi run release` | [release.json](release.json) and `dist/release/0.1.0/` |

## Plan items

| # | Plan item | Result |
| --- | --- | --- |
| 1 | **Signed installers, offline installer, tool packs, upgrade recovery.** Windows: NSIS installer (Authenticode, test certificate) with a minisign update signature; offline-installer variant with WebView2; signed routing tool pack (`.sgistool`, Ed25519) that verifies before use and keeps the previous version; updates only on request, a failed update changes nothing; previous installer kept; newer-format projects open read-only and are never overwritten; backup before migration | **Pass (Windows).** Linux and macOS are not supported in this release. A trusted certificate is pending |
| 2 | **Staging.** Infrastructure as code, TLS, CDN rules, immutable artifacts, separate data plane, least privilege, backup restore, alerts | **Pass on the reference machine** (19/19 checks; restore drill). Cloud staging is pending an account |
| 3 | **Release matrix.** Browsers, touch, keyboard, accessibility, high DPI | **Pass:** Edge, Chrome, WebKit, Android and iPhone emulation, high DPI (4/4 tests each, axe WCAG 2.1 A/AA clean). Firefox is blocked by a missing system runtime; real Safari/iOS and a screen-reader pass are open |
| 4 | **Offline demo on a clean install.** Local media, no credentials, every tool family, packs, edit, export, reopen, no silent internet fallback, recovery when an asset is missing, upgrade | **Pass** with the app's offline switch and a dead proxy. The OS firewall run needs an administrator prompt |
| 5 | **Failure cases.** Outages, quotas, isolation, job failures, interruption, payload validation, publish/unpublish through the cache | **Pass** (details below) |
| 6 | **Staged rollout.** Additive migrations, independent rollback, desktop recovery | **Documented and tested** ([runbook](../../../infra/staging/README.md)): a separate `migrate` step; old API binaries keep working on the migrated schema; previous installer; read-only newer projects |

## Results

**Acceptance record.** 181 of 181 capabilities (106 P0, 75 P1) in 44 cases. Each has proof in a
passing gate and a named assertion whose file and text are verified mechanically. Seven
capabilities got new tests in this phase.

**Staging** ([staging.json](staging.json)):
- TLS from the pinned Caddy 2.11.9 edge, with HSTS and security headers, and no server banner.
- An unknown host name is not served the app.
- Hashed assets and versioned data are immutable.
- Web builds are versioned.
- Accounts are isolated, and cookies are Secure.
- A public map is cacheable for at most 60 s; after unpublishing it returns 410 with `no-store`.
- The service account cannot run `CREATE TABLE` or `DROP TABLE` on core tables and is not a
  superuser.
- Metrics need the token, and no alert fired.
- **Restore drill:** a backup (pg_dump plus object store) was restored into a fresh database and
  store with a second API. Row counts matched in every table; the original account signed in; its
  vector layer returned the same 2,975 features and its raster the same pixel value. It took about
  3 seconds.

**Offline walkthrough on the installed app** ([walkthrough.json](walkthrough.json)):
- Installed from a copied installer into an empty folder, with PATH limited to Windows system folders.
- **Session 1:**
  - search "Stadhuis Delft" and route to it (867 m);
  - 29-sample elevation profile;
  - about 100,700 people within 5 minutes;
  - cloud mask, NDVI and NDVI change from two local Sentinel-2 files;
  - slope and flow accumulation;
  - De Bilt station observations;
  - chart data;
  - working-copy edit with undo and redo;
  - GeoTIFF and PDF export;
  - the routing tool pack and the Luxembourg City region pack installed from local files, then
    search ("Gare", 5 hits) and a 1,546 m route in Luxembourg, offline.
- **Session 2** (after a restart): all 13 layers, the edit history and routing intact.
- No external request in either session; the reinstall over the existing install worked; the
  uninstall was clean.

**Failure cases**
- **Outages** (`rust/workspace-data/tests/outages.rs`): 429, 503, 500, 403, 404, a hang (timeout
  in 2 s), oversized responses (announced and streamed), a truncated body, a dropped connection, a
  redirect loop, and a redirect to a private address for hosted fetches. Each ends in a readable
  message within the time limit.
- **Refresh:** a failing feed keeps the last verified snapshot (`services.rs`).
- **Quotas:** active jobs, upload space and layers per user, refused with a reason and an action
  (`api.rs`).
- **Isolation:** `api.rs`, `jobs.rs`, staging.
- **Job failures and leases:** `jobs.rs`, Phase 3.
- **Kill during save:** 25 hard kills (`crash_recovery.rs`).
- **Payload validation and CSRF:** `api.rs`.
- **Publish and unpublish through the cache:** staging.
- **Newer-format projects:** store and API tests.

**Budgets** ([budgets.json](budgets.json)):
- Desktop cold start to the start screen: 0.55 s p95 (budget 5 s).
- 2D and 3D frames: 8.4 ms p95 (budgets 25 and 40 ms), with no stall over 150 ms.
- Identify: 32 ms; place lookup: 21 ms (budget 250 ms).
- Installer: 72 MiB (budget 150); installed: 280 MiB (budget 350).
- **Not met:** desktop memory, at 715 MiB in 2D (budget 650) and 1.59 GiB in 3D (budget 1.2 GiB),
  measured without a debugger attached. See decision 0025.
- The hosted, long-job and country-route measurements are in budgets.json once their runs complete.

## Open items (need a person, an account or another machine)

- A trusted code-signing certificate.
- A cloud staging account.
- The walkthrough with an OS firewall block (administrator).
- Firefox (Visual C++ runtime, administrator).
- Real Safari and iOS devices.
- A screen-reader pass.
- The 5-person navigation test.
- Linux and macOS.
- The desktop memory budget.
