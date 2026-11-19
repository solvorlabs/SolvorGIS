# Infrastructure

Hosted environments (development, staging, production), deployment, backup/restore, alerting and
runbooks arrive in Phase 8 as infrastructure as code. Phase 0 provides:

- per-environment, non-secret configuration in `config/*.toml` (loaded by `rust/web-api`);
- the pinned Linux graph-builder container (`ghcr.io/valhalla/valhalla:3.9.3`) used by
  `pipelines/public-data/build_graphs.py`;
- CI workflows in `.github/workflows/`.
