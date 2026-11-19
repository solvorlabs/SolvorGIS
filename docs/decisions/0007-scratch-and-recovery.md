# 0007 — Workspace layout, scratch disposal and recovery

**Status:** Accepted (design; implemented in Phases 1–3) · 2026-11-19

## Layout (`rust/project-store::WorkspaceLayout`)

| Directory | Contents | Lifetime |
| --- | --- | --- |
| `projects/<id>/` | `project.sqlite` (metadata, edits, job state), GeoPackage working copies | user-owned |
| `blobs/sha256/aa/bb/<digest>` | immutable, verified asset bytes shared across projects | ref-counted by pins and readers |
| `packs/<pack>/<version>/` | installed data and tool packs, with signed manifests | switched atomically on update |
| `cache/` | transient streaming cache | LRU, unpinned entries only, default cap 2 GiB |
| `scratch/<job-id>/<generation>/` | job intermediates | deleted at terminal job state |

## Rules

1. **Stage, validate, then commit.** Outputs are written under `scratch/<job>/<gen>/`,
   validated, then moved into place with an atomic rename on the same volume. On another volume,
   the file is copied to a temporary name, fsynced and renamed. A project references an output
   only after the commit.
2. **Scratch is reserved before a job starts.** The job estimate includes scratch high-water.
   The runner refuses to start when free space is below that estimate plus a safety margin. This
   is a typed `disk_space` error with an AOI or resolution action.
3. **Disposal.** Cancelled, failed and succeeded jobs delete their scratch generation. At
   startup the store deletes `scratch/*` entries whose job is terminal or unknown, and
   generations older than the current one. Running jobs are rehydrated or marked retryable
   (Phase 3). Isolated workers are killed after the cancellation grace period, and their scratch
   is collected.
4. **Crash recovery.** SQLite runs in WAL mode with transactional autosave. Before a schema
   migration the store copies `project.sqlite` to a recoverable backup, then rolls forward. A
   partially downloaded blob stays in `*.part` with its expected digest and resumes from verified
   ranges. Pack updates keep the old version usable until the new one verifies.
5. **Native processes.** GDAL, GRASS and Valhalla run in child processes (routing worker,
   hydrology job) so a crash cannot corrupt the shell. The Phase 0 shell runs GDAL tile reads
   in-process; long or failure-prone GDAL operations move to the job worker in Phase 3.

## Phase 0 evidence

- The shell verifies every pack entry's SHA-256 at startup (31 ms for 54 MB) and serves bytes
  only by manifest ID. Tampering aborts startup (`packs.rs` tests).
- The proof harnesses run in temporary directories and remove them. The installer test
  uninstalls with 0 residual files.
