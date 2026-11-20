# 0018 — Vector analysis engine and the job backbone

**Status:** Accepted (Phase 3) · 2026-11-20

## Decision

### One engine on files

All analysis lives in `rust/workspace-data/src/analysis/`. It runs on files: every input is a
GeoPackage layer, and the result is a GeoPackage (vector) or a GeoTIFF (density).
- **Public inputs** are read in place from the pinned, immutable data set.
- **User datasets** are first exported to a snapshot at the pinned revision.

Because the engine never touches a store, the same code runs on the desktop (GeoPackage store)
and hosted (PostGIS store), in-process or in an isolated worker process. Outputs are
byte-for-byte reproducible: the Phase 3 gate compares output digests between desktop and web
for every chain step.

| Tools | |
| --- | --- |
| Overlay | buffer (metres, segments, dissolve) · dissolve (group-by fields, count/sum/mean/min/max/first) · clip · intersection · difference · polygon overlay (union / identity / symmetric difference) |
| Joins and proximity | point in polygon · spatial join (intersects / within / contains / within a distance; one-to-one, one-to-many, summary) · attribute join · k-nearest · proximity · centroids |
| Clustering and density | DBSCAN · kernel density (quartic or Gaussian; points or weight per km²; optional mask) |

**Working CRS.** One projected CRS per job, chosen as follows:
- the inputs' own CRS, when all inputs share one metric projected CRS that is not a Mercator
  variant (exact: no transformation at all);
- otherwise the UTM zone of the combined extent's centre (scale error at most 0.04 %);
- otherwise (wider than 12° or beyond 80° latitude) a Lambert azimuthal equal-area projection
  centred on the extent.

Distances between points are always geodesic: Karney's algorithm on WGS 84, through
`geographiclib-rs`.

**Candidate search.** Every pairwise operation first filters candidates by envelope in an
R-tree (`rstar`), then runs the exact GEOS predicate. Large clip and overlay polygons are cut
into pieces of at most 256 vertices before indexing (`geom::subdivide`); the pieces cover the
polygon exactly. k-nearest widens its search envelope until the k-th exact distance is provably
smaller than anything outside it (the planar/true scale bound is kept per working CRS).

**Explicit choices.** A choice that would change the result is never defaulted silently. When
an input has invalid geometries, a point lies exactly on a polygon boundary, a result collapses
to a lower dimension, or a join key is duplicated, and no policy was given, the job stops with
`choice_required`. The error names the option (`options.invalid`, `boundary`, `collapse`,
`duplicates`) and its values. The UI offers the answers as buttons, and each answer re-runs the
job with that option set.

**Matching rules.**
- NULL keys never match.
- Numeric and text keys compare by their text form (5, 5.0 and "5" match).
- A one-to-one spatial join keeps the match with the largest overlap, the longest shared
  length, or the smallest distance; ties go to the lowest id.
- DBSCAN numbers clusters by their lowest-id point; noise is -1.
- A DBSCAN border point joins the cluster of its lowest-id core neighbour.

**Partitioned DBSCAN.** Each partition computes exact neighbourhoods for its own points, with an
`eps` halo. Core points are then joined in one global union-find. As a result, tiling never
changes labels; this is tested against an untiled run, with a cluster that crosses a partition
edge.

**Kernel density.** The grid is computed in bands, and each band takes every point within one
kernel radius, so values are exact across band edges. Units are points (or weight) per km².
The surface integral is reported, and is about 1 per point.

### Jobs

| | Desktop | Hosted |
| --- | --- | --- |
| Store | `jobs.sqlite` in the workspace (`LocalJobStore`) | PostgreSQL (`PgJobStore`, migration 0003) |
| Claim | `BEGIN IMMEDIATE` transaction | one statement with `FOR UPDATE OF j SKIP LOCKED`: the row lock lasts only for that statement |
| Lease | token and expiry; heartbeat every 5 s outside the claim; progress, finish and cancel acknowledgements require the token | same |
| Recovery | on start, `running` jobs become `failed` (`interrupted`, retryable); queued jobs resume | expired leases return to the queue (`reap_expired`), or fail after 3 attempts |
| Worker | `solvor-desktop --analysis-worker <dir>` | `solvor-web-api --analysis-worker <dir>` |

- **States:** `queued`, `running`, `cancel_requested`, `cancelled`, `failed`, `succeeded`.
  Identifiers are typed (`job_…`, `chain_…`, `recipe_…`) and validated on parse.
- **Chains and batches** are submitted together. A job runs when its dependencies succeeded and
  its chain is under `maxParallel`. When a step fails or is cancelled, the queued jobs downstream
  are cancelled with `dependency_failed`, and completed outputs stay usable. A retry re-queues
  the job, and the dependents it cancelled, under the next *generation*.
- **Staging** goes to `staging/<job>/<generation>/` (inputs, `job.json`, worker log, result).
  It is removed when a job succeeds or is cancelled. Failed jobs keep it for 24 h. Garbage
  collection removes older generations and unknown jobs, both at runner start and every 10 s.
- **Supervision.** The worker reports progress as work done of a known total, or with an unknown
  total (indeterminate). Cancellation is cooperative: the runner writes a `cancel` marker, which
  the worker checks between batches. A worker that has not stopped after the grace period (5 s)
  is killed. The staging tree is measured against the scratch budget (4 GiB by default; kernel
  density also checks its estimate before starting), and free disk space is checked first.
- **Classes.** Slow jobs (more than 50,000 input features, or a grid larger than 4 million cells)
  and interactive jobs run in separate worker pools (1 and 2 workers by default). A slow job
  also gets a larger GDAL cache: 512 MB instead of 128 MB.
- **Registration.** The runner validates the output (feature count, valid geometries) and
  registers it as an ordinary user dataset. Its lineage records the tool, the full spec, the
  pinned inputs, the engine identity (Solvor engine, GDAL and GEOS versions), the working CRS,
  the digest and the statistics. The outcome is then committed under the lease. If the lease was
  lost meanwhile, the dataset is dropped again.
- **Typed errors** carry a code, a message, an action and a retryable flag. The codes are
  `invalid_input`, `invalid_crs`, `invalid_geometry`, `choice_required`, `offline_coverage`,
  `disk_space`, `missing_resource`, `dependency_failed`, `cancelled`, `interrupted` and
  `internal`.

### Recipes

A recipe is a saved chain:
- the steps' specs with their pinned inputs (dataset revision, data-set version);
- the dependency graph;
- the engine identity;
- the output digests of the run it was saved from.

A replay first resolves the inputs against the project. A changed revision, a missing dataset
or another data-set version comes back as `unresolved`, with choices such as "use revision 7".
Nothing is submitted until every input is resolved. The replay reports whether the engine is the
same, and the UI compares the new digests with the recorded ones.

## Why

- **Files as the engine boundary** give one implementation for both targets, plus process
  isolation for free: a stuck native call can be killed without taking the app or API down.
  Reproducibility then follows from pinned inputs.
- **Lease tokens** make "who may commit" explicit, so a worker that stalls past its lease cannot
  overwrite a newer run.
- **Explicit policies** keep results honest: a boundary point or a dropped sliver is a decision,
  not a library default.

## Evidence

- `rust/workspace-data/tests/analysis.rs`: 13 tests against closed-form or hand-computed answers.
- `rust/workspace-data/tests/jobs.rs`: state machine, isolated workers, chains, recipes,
  mid-run cancel, kill after grace, scratch budget.
- `rust/web-api/tests/jobs.rs`: `SKIP LOCKED` claims, fencing, reaping, HTTP chain over public
  layers, replay.
- The [Phase 3 exit gate](../evidence/phase3/README.md): an independent OGR/GEOS oracle, web and
  desktop UI, the cancel/retry trial.

## Revisit when

- Inputs exceed memory: today a job loads its layers into memory. Stream through the R-tree in
  partitions, as DBSCAN and kernel density already do.
- Analysis should run in PostGIS directly: the hosted store could then skip the export snapshot.
- Hosted traffic needs dedicated workers: run the runner in a separate service. The lease
  protocol already supports several workers.
