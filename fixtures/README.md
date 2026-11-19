# Fixtures

- `small/` — committed, redistributable fixtures. Digests, sources, licences and expected values
  are in `manifest.json`.
- `large/manifest.json` — Ed25519-signed manifest of large upstream payloads (`large/data/`,
  git-ignored). Run `pixi run fixture-sync` to download and verify them.
- Rebuild with `pixi run python pipelines/public-data/build_fixtures.py [--only STEP]`; re-sign
  large payloads with `pipelines/public-data/fixture_manifest.py sign` (maintainers).

See `docs/decisions/0003-fixtures.md`.
