# 0012 — Hosted projects, accounts and public map publishing

**Status:** Accepted · 2026-11-19

## Decision

The hosted backend is one Rust service, `rust/web-api` (axum 0.8, sqlx 0.8), on PostgreSQL 17
with PostGIS 3.5. It serves the API, the built web app (SPA fallback) and the immutable data
set. For local development, `infra/docker-compose.dev.yml` runs PostGIS on port 54329.

**Accounts and sessions.** Passwords are hashed with argon2id. Login does a constant-time
dummy verify for unknown emails. A session is a 256-bit random token in an `HttpOnly;
SameSite=Lax` cookie (`Secure` in staging and production); only its SHA-256 is stored, and
sessions expire after 30 days. Every state-changing request must carry
`X-Solvor-Request: 1`. A cross-site form cannot set that header, and the JSON body limit is
enforced. Every project query is scoped by `owner_id`; the API tests verify that one user
cannot see another user's projects.

**Projects.** The document is JSONB, validated against the shared contract
(`project.schema.json` v2) and migrated on read by `project-store::migrate_document`.
Saves use optimistic concurrency: a save carries `baseRevision`, and a stale base returns
409, which both transports map to `ConflictError`. Each save appends a row to
`project_revisions`. The project extent is stored as a PostGIS polygon with a GiST index, so
the project list can filter by bounding box.

**Publishing.**
1. Publishing requires `consent: true`. The UI asks for it with an explicit checkbox that
   says the map and its layers become public.
2. A publication snapshots the **current committed revision**, never an unsaved draft. The
   server publishes its head revision, and the Publish button stays disabled until autosave
   reports *Saved*.
3. The published document is sanitized. Only layers whose data set is public in the catalogue
   are kept, and private fields are dropped (contract: `publication.schema.json`). Layers that
   were removed are reported back to the publisher.
4. The share link is shown only after the browser reads the published map **and** its tile
   source through the public access path (`GET /api/v1/public/{token}`, then a Range
   request for the PMTiles header).
5. Public maps are cached for 60 s. After unpublish the token returns **410 Gone** with
   `no-store`, and the viewer fetches with `cache: "no-cache"`, so unpublishing reaches open
   links on the next load.
6. `viewerVersion` is recorded. A viewer older than the publication asks the user to reload
   instead of rendering it wrongly.

## Why

One process keeps the Phase 1 deployment simple and matches the desktop adapter one to one.
Exact queries run the same `gis-engine` code on both sides, so desktop–hosted parity is a
byte-for-byte comparison (exit gate). Cookie sessions plus a custom header avoid putting
tokens in JavaScript.

## Revisit when

* data moves to object storage/CDN (the `/data` contract stays the same);
* teams and sharing with named users arrive (row-level ownership becomes membership);
* sign-in needs SSO or email verification (Phase 9 hardening).
