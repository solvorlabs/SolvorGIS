# 0017 — Project packages: plan, transfer, install, deduplicate

**Status:** Accepted (Phase 2) · 2026-11-19 · refines [0010](0010-offline-packs.md)

## Decision

A **project package** is a regional cut of the public data set, plus the project document and
the project's own layers, described by one manifest. It is built by the hosted API or by the
desktop. It is installed by the desktop from a link or from a single `.sgispack` file (named
`.solvorpack` before 2026-11-23; such files have the same content and still import).

### Manifest

```text
Manifest { id, name, createdAt, coverage {bbox, minZoom, maxZoom}, totalBytes,
           project (document, dataSet re-pointed at the package), entries[] }
entry    { path, sha256, bytes, role }   role ∈ catalog | tiles:<name> | features | elevation | style | user-layer
```

* **Tiles** are extracted from each PMTiles archive for the bbox and zoom range, giving new
  PMTiles v3 archives (`pmtiles.rs`: Hilbert tile IDs, clustered, with directory
  compression). Their sizes are **exact**: the planner sums the actual tile byte ranges.
* **Features** are clipped from the data set's GeoPackage with `ogr2ogr`-equivalent
  translation. The estimate uses the share of features inside the area (R-tree counts) times
  the file size. **Elevation** is a GDAL window of the DEM.
* **User layers** are exported to one GeoPackage per dataset. Their registry record goes with
  them, so lineage and refresh settings survive.
* The catalog in a package lists only the files that are in the package. `DataSet::from_package`
  trusts it through the manifest digests, not through the Ed25519 data-set signature
  (`trust: "package-digests"`). The project's `dataSet` is re-pointed at the package's ID and
  version, so the original pinned public version is kept as provenance.
* Builds are deterministic for the same inputs (`OGR_CURRENT_DATE` fixed, stable ordering), so
  equal content gives equal digests, and deduplication works across builds.

### Transfer and install (desktop)

1. `GET <link>` returns `{manifest, filesBase}`. The link token is the capability: it works
   without the owner's session, can be revoked (DELETE), and is never derived from user data.
2. Each missing entry streams to `blobs/sha256/tmp/<sha256>.part`. After an interruption (pause,
   app closed or killed, network loss) the next attempt sends `Range: bytes=<have>-`. A 200
   answer instead of 206 restarts that file. Progress counts the kept bytes.
3. Each file is verified against its SHA-256 before it enters the content-addressed blob store
   (`blobs/sha256/aa/bb…`). A file that fails twice stops the install with a readable
   message. Files already present (from another package or project) are counted as reused and
   not downloaded.
4. When every entry is present, the package is recorded (`packs/<id>/pack.json`) and a local
   project is created from it. Its user layers are imported into the project GeoPackage, so
   they are editable offline. The public layers stay read-only.

A `.sgispack` file is the same content in one container: the magic `SOLVORPK`, the manifest
length and the manifest, then the entries in manifest order. Import streams each entry
through the same verification.

### Storage controls

The Offline panel lists installed packages, with the shared bytes counted once. *Verify*
re-hashes every entry. *Repair* drops corrupt blobs (after closing GDAL handles, which
Windows requires) and downloads them again from the recorded link. A package installed from a file asks for the file again. *Delete* removes the
package record, and blob GC removes only blobs no package or project still references.

## Why

Content addressing gives resumable, verifiable transfers and cross-project deduplication from
the same mechanism. A single container covers air-gapped hand-over. Re-pointing the project
at the package keeps the "public sources are pinned" guarantee: the package's public data is a
byte-exact subset of the pinned version, and its catalog says so.

## Evidence

`rust/workspace-data/tests/packages.rs` covers planning, an interrupted and resumed transfer
through a throttled server, container round trips, deduplication, corruption repair and GC.
The [Phase 2 exit gate](../evidence/phase2/README.md) covers a hosted build from the UI, a
desktop download interrupted by closing the app, a resume after relaunch (HTTP 206 seen by the
proxy), and reopening and editing with networking blocked.

## Revisit when

* Packages need to be signed by the server (sharing outside the issuing deployment): sign the
  manifest with the deployment key and verify it before transfer.
* Rasters beyond the DEM and imagery tiles need regional cuts: add COG windowing per entry.
