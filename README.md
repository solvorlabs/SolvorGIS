# Solvor GIS

An offline-capable desktop and hosted web GIS workstation. It has one shared map workspace
(TypeScript/React/MapLibre), a Tauri desktop shell, a Rust engine over GDAL/PROJ/GEOS, a Valhalla
routing worker, GRASS hydrology as an optional tool pack, and Cairo print/export.

**Status:** Phase 0 (foundations) is complete on Windows. Linux and macOS proofs are still
pending. See the [Phase 0 evidence](docs/evidence/phase0/README.md).

## Quick start

```powershell
pixi install
pixi run bootstrap
pixi run test
```

The full walkthrough, prerequisites and troubleshooting are in [docs/setup.md](docs/setup.md).

## Layout

| Path | Responsibility |
| --- | --- |
| `apps/web` | Browser bootstrap, hosted transport, Vite build modes |
| `apps/desktop` | Tauri shell (`src-tauri`), local transport, `solvor://` protocol, packaging and signing |
| `packages/workspace-ui` | Shared map workspace, Phase 0 shell proof scenario |
| `packages/contracts` | JSON Schemas, generated TypeScript types, Ajv validation |
| `rust/contracts` | Rust types generated from the same schemas, cross-language decoding tests |
| `rust/gis-engine` | GDAL/PROJ/GEOS bindings and the native toolchain self-test |
| `rust/project-store` | Workspace layout and the digest-addressed blob store |
| `rust/public-data` | Source delivery-path model (download planner later) |
| `rust/web-api` | Hosted API skeleton with per-environment config |
| `rust/print-export` | Print scene, Cairo PDF/SVG, bounded-band PNG/JPEG |
| `workers/routing` | Valhalla 3.9.3 library worker (JSON lines over stdio) and build recipe |
| `workers/hydrology` | GRASS r.watershed job and tool-pack install test |
| `pipelines/public-data` | Fixture builder, signed manifest, Linux graph build |
| `fixtures` | Small committed fixtures and the signed manifest for large ones |
| `tests/proofs` | Phase 0 proofs and offline tests |
| `docs` | Setup, decision records, licences, evidence |
| `infra` | Hosted environments (Phase 8) |
