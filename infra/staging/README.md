# Hosted operations: staging, deployment and runbook

`scripts/staging.py` runs a production-like staging stack on one Windows machine and proves it.
A cloud deployment uses the same pieces with managed equivalents. Evidence:
[docs/evidence/phase8/staging.json](../../docs/evidence/phase8/staging.json).

```powershell
pixi run python scripts/staging.py all     # up, check, backup/restore drill, writes the evidence
pixi run python scripts/staging.py down
```

## What runs

| Piece | Staging (this machine) | Cloud |
| --- | --- | --- |
| Edge | Caddy 2.11.9 (pinned, SHA-512 checked) at `https://localhost:8443`, local CA | ACME certificate; CDN in front with the same cache rules |
| API and web app | `solvor-web-api` release build, `SOLVOR_ENV=staging`, generated `staging.toml` | the same binary or image, one or more instances behind the CDN |
| Web artifacts | `~/.solvor-build/staging/web/<content hash>/`, read-only, never overwritten; `current` names the live one | object storage bucket with versioned prefixes; switching versions is a pointer change |
| Database | its own PostgreSQL 17 / PostGIS 3.5 cluster on port 54339 (separate data plane) | managed PostgreSQL with PostGIS, private network only |
| Object store | `~/.solvor-build/staging/files` (file://) | a volume or file share per environment (the API supports file:// stores) |
| Secrets | `~/.solvor-build/staging/secrets.json`, random, outside the repository | the platform's secret store, injected as environment variables |

### Credentials (least privilege)

- `solvor_migrator` owns the schema and runs `solvor-web-api migrate`
  (`SOLVOR_MIGRATION_DATABASE_URL`). It is used only during a deployment.
- `solvor_app` is the service account (`SOLVOR_DATABASE_URL`, with `SOLVOR_SKIP_MIGRATIONS=1`).
  It has data rights on the core tables and **no DDL there**. The check proves `CREATE TABLE`
  and `DROP TABLE projects` are refused. It may create tables only in the `userdata` schema,
  where each imported dataset gets its own table at run time.
- The administrator (`staging_admin`) installs PostGIS, grants rights and takes backups.
- `SOLVOR_METRICS_TOKEN` is held by monitoring only. Without it, `/api/v1/metrics` is 404, and
  the edge answers it only from the machine itself.

### Cache rules (edge and CDN)

| Path | Cache-Control | Why |
| --- | --- | --- |
| `/assets/*` (hashed web build) | `public, max-age=31536000, immutable` | names change with content |
| `/data/<dataset>/<version>/…` | `public, max-age=31536000, immutable` (set by the API) | versioned paths never change |
| `/api/v1/public/<token>` (published map) | `public, max-age=60` | **revocation window: 60 s** |
| revoked publication | `410`, `no-store` | |
| everything else under `/api/` | not cacheable (cookies, per user) | |

## Deploy

1. Build the release binary and the web app; record their digests.
2. Upload the web build to a new versioned folder (never overwrite one).
3. Run `solvor-web-api migrate` with the migrator credentials. Migrations only add things, so
   the previous API version keeps working against the migrated database during the window.
4. Start the new API instances with the service account and wait for `/api/v1/catalog`.
5. Point `current` (or the CDN origin path) at the new web version.
6. Watch the alerts for 30 minutes.

**Roll back:** point `current` at the previous web version and start the previous API binary.
Both work with the migrated schema, because migrations are additive. Never roll a migration back
by hand. Restore from a backup only for data loss.

## Backup and restore

- **Backup:** `pg_dump -Fc` as the administrator, plus a copy of the object store and a
  manifest (dump digest, file count, bytes). Keep daily copies for 30 days, and keep them off the
  database host.
- **Restore drill** (`staging.py drill`):
  1. Restore into a fresh database as the administrator, keeping owners and grants, and skipping
     the PostGIS extension entry, which already exists.
  2. Copy the object store into place.
  3. Start a second API against them.
  4. Verify: row counts match table by table; every blob is present; the original account signs
     in to the restored service; its vector layer returns the same number of features; its
     raster returns the same pixel value. The last run took under 4 seconds for the staging data.

## Alerts

Rules: [alerts.yml](alerts.yml) (Prometheus format). `staging.py check` evaluates the same
thresholds on two scrapes.

| Alert | Threshold | First response |
| --- | --- | --- |
| <a id="api-errors"></a>ApiErrorRateHigh | over 2 % 5xx over 5 min | check the API log for the failing route; roll back if it started with a deploy |
| <a id="stuck-jobs"></a>StaleJobLeases | any expired lease for 10 min | the runner re-queues expired leases; if they persist, restart the API instance holding them (job IDs are in the log) |
| JobQueueOld | oldest queued job over 10 min | add workers (`[jobs] slow_workers`) or find the job that blocks the lane |
| <a id="provider-degradation"></a>UpstreamThrottling | over 20 refusals in 15 min | an upstream service (OpenStreetMap, WorldPop, a STAC catalogue) is limiting us; check its status page; the app tells users and keeps last verified snapshots |
| <a id="download-errors"></a>DownloadErrors | over 10 in 15 min | check object store health and free space; packages are served by digest, so a missing blob is a storage fault |
| <a id="storage-growth"></a>StorageGrowthFast / DatabaseLarge | over 5 GB/hour / over 50 GB | find the account behind it (per-user quotas apply); expired packages and scratch are cleaned automatically |

## Runbook: other cases

- **Invalid source withdrawal** (a public data revision must be pulled): build and sign a new
  data set version without it, deploy it as the new `dataset_dir`, and keep the old version only
  for projects that pin it, with a notice. Never edit a published data set in place.
- **Signed release rollback (desktop):** each release folder keeps the previous signed installer.
  Installing it over a newer version keeps projects. A project already saved in a newer format
  opens read-only in the older app, which refuses to overwrite it.
- **Restore after data loss:** stop the API, restore the latest good backup with the drill
  procedure into a new database, verify, then point the service at it.
