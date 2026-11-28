#!/usr/bin/env bash
# One-time setup of the Solvor GIS VM (Ubuntu 24.04). Run as root from a checkout of the repository:
#   sudo bash infra/vm/setup.sh
# Safe to run again: it creates only what is missing and never replaces existing secrets.
# Not yet run on a real VM; see infra/vm/README.md ("Status").
set -euo pipefail

if [[ $EUID -ne 0 ]]; then echo "run with sudo" >&2; exit 1; fi
. /etc/os-release
if [[ "${VERSION_ID:-}" != "24.04" ]]; then echo "warning: written for Ubuntu 24.04, this is ${PRETTY_NAME:-unknown}" >&2; fi
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

echo "== packages: PostgreSQL 16 + PostGIS 3, Caddy, build tools"
apt-get update
apt-get install -y postgresql-16 postgresql-16-postgis-3 debian-keyring debian-archive-keyring \
  apt-transport-https curl gnupg git build-essential openssl rsync unzip
if ! command -v caddy >/dev/null; then
  curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' | gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
  curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' > /etc/apt/sources.list.d/caddy-stable.list
  apt-get update
  apt-get install -y caddy
fi

echo "== service account and folders"
id solvor >/dev/null 2>&1 || useradd --system --home /var/lib/solvor --shell /usr/sbin/nologin solvor
install -d -o solvor -g solvor -m 0750 /var/lib/solvor /srv/solvor/files
install -d -o root -g root -m 0755 /srv/solvor /srv/solvor/site /srv/solvor/downloads /srv/solvor/web \
  /srv/solvor/datasets /opt/solvor /opt/solvor/releases
install -d -o root -g solvor -m 0750 /etc/solvor
install -d -o caddy -g caddy -m 0755 /var/log/caddy

echo "== database roles (least privilege, as in infra/staging/README.md)"
SECRETS=/root/solvor-db.secrets
if [[ ! -f $SECRETS ]]; then
  umask 077
  cat > $SECRETS <<EOF
MIGRATOR_PASSWORD=$(openssl rand -hex 24)
APP_PASSWORD=$(openssl rand -hex 24)
METRICS_TOKEN=$(openssl rand -hex 24)
EOF
fi
# shellcheck disable=SC1090
. $SECRETS
psql_admin() { sudo -u postgres psql -v ON_ERROR_STOP=1 -qtA "$@"; }
for role in solvor_migrator solvor_app; do
  pw=$([[ $role == solvor_migrator ]] && echo "$MIGRATOR_PASSWORD" || echo "$APP_PASSWORD")
  if [[ "$(psql_admin -c "SELECT 1 FROM pg_roles WHERE rolname = '$role'")" != "1" ]]; then
    psql_admin -c "CREATE ROLE $role LOGIN PASSWORD '$pw' NOSUPERUSER NOCREATEDB NOCREATEROLE"
  fi
done
if [[ "$(psql_admin -c "SELECT 1 FROM pg_database WHERE datname = 'solvor'")" != "1" ]]; then
  psql_admin -c "CREATE DATABASE solvor OWNER solvor_migrator"
fi
psql_admin -d solvor -c "CREATE EXTENSION IF NOT EXISTS postgis"
psql_admin -d solvor -c "REVOKE ALL ON DATABASE solvor FROM PUBLIC; GRANT CONNECT ON DATABASE solvor TO solvor_app;
  REVOKE CREATE ON SCHEMA public FROM PUBLIC; ALTER SCHEMA public OWNER TO solvor_migrator"

ENVFILE=/etc/solvor/solvor.env
if [[ ! -f $ENVFILE ]]; then
  umask 077
  cat > $ENVFILE <<EOF
SOLVOR_DATABASE_URL=postgres://solvor_app:${APP_PASSWORD}@127.0.0.1:5432/solvor
SOLVOR_METRICS_TOKEN=${METRICS_TOKEN}
EOF
  chown root:root $ENVFILE
  chmod 0600 $ENVFILE
fi
install -m 0644 "$HERE/production.toml" /etc/solvor/production.toml

echo "== edge and service"
install -m 0644 "$HERE/Caddyfile" /etc/caddy/Caddyfile
caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile
install -m 0644 "$HERE/solvor-web-api.service" /etc/systemd/system/solvor-web-api.service
systemctl daemon-reload
systemctl enable postgresql caddy solvor-web-api >/dev/null
systemctl reload caddy || systemctl restart caddy

if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then
  ufw allow 80/tcp && ufw allow 443/tcp
fi

cat <<EOF

Setup done. Next (infra/vm/README.md):
  1. build the API:      sudo bash infra/vm/deploy-api.sh
  2. upload the site, web app, data set and downloads from Windows (README, "Upload")
Database secrets: $SECRETS (root only). Service secrets: $ENVFILE.
EOF
