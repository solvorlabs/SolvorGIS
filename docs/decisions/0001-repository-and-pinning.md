# 0001 — Repository layout, pinned toolchains and root targets

**Status:** Accepted · 2026-11-19

## Decision

- One repository with the layout from the implementation plan: `apps/`, `packages/`, `rust/`,
  `workers/`, `pipelines/`, `fixtures/`, `tests/`, `infra/`, `docs/`. One extra crate,
  `rust/contracts`, holds the Rust side of the shared schemas.
- **Pinning.**
  - Rust: `rust-toolchain.toml` = 1.100.0, plus `Cargo.lock` (workspace, `--locked` in CI).
  - Node 24 LTS, pnpm 10.33, CMake 4.1, Ninja 1.13 and every native C/C++ library come from
    conda-forge, locked per target triple in `pixi.lock`. That lock covers win-64, linux-64,
    osx-64 and osx-arm64.
  - JS dependencies: exact versions plus `pnpm-lock.yaml` (`save-exact`, `engine-strict`).
  - Valhalla: `workers/routing/valhalla.pin.json` (tag and commit, verified at build) and the
    matching graph-builder image tag.
  - Each built native component writes a `bundle-manifest.json` per target triple with file
    digests.
- **Root targets** are pixi tasks with help text (`pixi task list`). They dispatch to
  `scripts/solvor.py` so Windows PowerShell and POSIX shells behave identically: `bootstrap`,
  `dev-web`, `dev-desktop`, `test`, `fixture-sync`, `bench`, `package-desktop`.
- **Configuration:** `config/{development,staging,production}.toml` plus matching Vite modes.
  Secrets are never committed.
- **Contracts:** JSON Schema draft-07 in `packages/contracts/schemas` is the source of truth.
  TypeScript types come from `json-schema-to-typescript` (CI fails if they are stale). Rust types
  come from `typify` at build time. Ajv and `jsonschema` validate the same examples. The Rust
  test round-trips every valid example losslessly.

## Evidence

- `pixi run test` passes on Windows with networking disabled through tool flags. It covers
  lint, typecheck, 9 contract tests, fmt, clippy `-D warnings`, the Rust tests, fixture
  verification, the toolchain self-test and 5 Python proof tests.
- Typify does not enforce `minProperties`, so schema validation, not type decoding, is the
  canonical gate in both languages (see `rust/contracts/tests/cross_language.rs`).

## Revisit when

- A second Rust consumer needs schema-driven types without a build script (consider
  checking generated Rust in, as we do for TypeScript).
- pixi cannot provide a component for a target (fall back to vcpkg for that triple only).
