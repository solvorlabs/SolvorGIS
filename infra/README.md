# Infrastructure

Hosted environments, deployment, backup/restore, alerting and the runbook are in
[staging/README.md](staging/README.md). `scripts/staging.py` runs and checks a production-like
stack on one machine; [staging/alerts.yml](staging/alerts.yml) holds the alert rules. Earlier
phases provide:

- per-environment, non-secret configuration in `config/*.toml` (loaded by `rust/web-api`);
- the pinned Linux graph-builder container (`ghcr.io/valhalla/valhalla:3.9.3`) used by
  `pipelines/public-data/build_graphs.py`;
- CI workflows in `.github/workflows/`.
