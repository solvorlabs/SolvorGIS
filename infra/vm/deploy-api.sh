#!/usr/bin/env bash
# Build and deploy the hosted API on the VM from the checkout in /opt/solvor/src.
#   sudo bash infra/vm/deploy-api.sh [--with-routing]
# --with-routing also builds the Valhalla routing worker (directions and drive-time areas on the
# example data set; about 20-40 minutes on 16 cores the first time). Online routing outside the
# installed data works without it.
# Each run makes a new folder under /opt/solvor/releases; `current` points at the live one.
# Roll back: sudo ln -sfn /opt/solvor/releases/<previous> /opt/solvor/current && sudo systemctl restart solvor-web-api
set -euo pipefail

if [[ $EUID -ne 0 ]]; then echo "run with sudo" >&2; exit 1; fi
SRC=/opt/solvor/src
WITH_ROUTING=0
[[ "${1:-}" == "--with-routing" ]] && WITH_ROUTING=1
cd "$SRC"

echo "== toolchains (pixi for GDAL/PROJ, rustup for the pinned Rust in rust-toolchain.toml)"
export PATH="$HOME/.pixi/bin:$HOME/.cargo/bin:$PATH"
command -v pixi >/dev/null || curl -fsSL https://pixi.sh/install.sh | bash
command -v rustup >/dev/null || curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain none
export PATH="$HOME/.pixi/bin:$HOME/.cargo/bin:$PATH"
pixi install --locked

echo "== build"
pixi run python scripts/solvor.py cargo build --release --locked -p solvor-web-api
STAMP="$(date -u +%Y%m%d-%H%M%S)-$(git rev-parse --short HEAD 2>/dev/null || echo local)"
REL=/opt/solvor/releases/$STAMP
install -d "$REL/bin"
install -m 0755 target/release/solvor-web-api "$REL/bin/solvor-web-api"
if [[ $WITH_ROUTING == 1 ]]; then
  pixi install --locked -e routing
  pixi run -e routing python workers/routing/build.py --jobs "$(nproc)"
fi
if [[ -d workers/routing/dist/x86_64-unknown-linux-gnu ]]; then
  cp -a workers/routing/dist/x86_64-unknown-linux-gnu "$REL/routing"
fi

echo "== migrate (schema owner) and grant the service account"
. /root/solvor-db.secrets
ENVDIR=$SRC/.pixi/envs/default
LD_LIBRARY_PATH=$ENVDIR/lib GDAL_DATA=$ENVDIR/share/gdal PROJ_DATA=$ENVDIR/share/proj \
  SOLVOR_MIGRATION_DATABASE_URL="postgres://solvor_migrator:${MIGRATOR_PASSWORD}@127.0.0.1:5432/solvor" \
  "$REL/bin/solvor-web-api" migrate
sudo -u postgres psql -v ON_ERROR_STOP=1 -q -d solvor -c "
  GRANT USAGE ON SCHEMA public TO solvor_app;
  GRANT USAGE, CREATE ON SCHEMA userdata TO solvor_app;
  GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO solvor_app;
  GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO solvor_app;
  GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA userdata TO solvor_app;
  GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA userdata TO solvor_app;
  ALTER DEFAULT PRIVILEGES FOR ROLE solvor_migrator IN SCHEMA public GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO solvor_app;
  ALTER DEFAULT PRIVILEGES FOR ROLE solvor_migrator IN SCHEMA public GRANT USAGE, SELECT ON SEQUENCES TO solvor_app;"

echo "== switch and restart"
ln -sfn "$REL" /opt/solvor/current
systemctl restart solvor-web-api
for _ in $(seq 1 60); do
  if curl -fsS http://127.0.0.1:8080/api/v1/catalog >/dev/null 2>&1; then
    echo "API is up: $REL"
    exit 0
  fi
  sleep 1
done
echo "API did not answer within 60 s; see: journalctl -u solvor-web-api -n 100" >&2
exit 1
