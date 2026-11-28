# Self-hosting on one Linux VM (pm2 + Cloudflare Tunnel)

The website, the downloads and the web app all run on one Ubuntu VM. pm2 keeps the processes
running and a Cloudflare Tunnel publishes them, so the VM needs no open inbound ports.

| Public address | What | Process (pm2) | Local port |
| --- | --- | --- | --- |
| `https://gis.solvor.co.in/` | website (static Astro build, `apps/site`) | `solvor-gis-site` (serve) | 4321 |
| `https://gis.solvor.co.in/downloads/` | installers, packs, checksums | `solvor-gis-downloads` (serve) | 4322 |
| `https://trygis.solvor.co.in/` | web app and its API | `solvor-gis` (`solvor-web-api`) | 8080 |

The web app needs PostgreSQL with PostGIS on the same VM. All three processes listen on
`127.0.0.1` only. The ports are examples; pick free ones and use them consistently below.

> **Hostnames:** Cloudflare's free certificate covers `example.com` and `*.example.com`, one
> level deep. A name two levels deep, such as `app.gis.example.com`, fails in the browser with
> `ERR_SSL_VERSION_OR_CIPHER_MISMATCH` unless you buy Advanced Certificate Manager. Use names
> like `gis.example.com` and `trygis.example.com`. The website links to the web app address in
> `apps/site/src/data/site.ts` (`SITE.app`).

Everything lives in one folder, `~/solvorgis` below:

```
~/solvorgis/
  SolvorGIS/              the repository (built here)
  config/production.toml  web app config
  data/datasets/          the example data set (copied from the build machine)
  data/files/             user uploads
  www/downloads/<ver>/    release folder (copied from the build machine)
  ecosystem.config.cjs    pm2 apps
```

---

## One-time setup

### 1. Packages

Ubuntu 24.04:

```bash
sudo apt update
sudo apt install -y build-essential git curl openssl x11proto-dev postgresql-16 postgresql-16-postgis-3
curl -fsSL https://pixi.sh/install.sh | bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain none
source ~/.bashrc; source ~/.cargo/env
```

- pixi provides GDAL, PROJ, Cairo, Node and pnpm, pinned in `pixi.lock`.
- rustup installs the Rust version pinned in `rust-toolchain.toml` on the first build.
- `x11proto-dev` provides X11 header files that pixi's Cairo needs at build time.

You also need Node.js with npm for pm2 and the static file server. If you don't have them yet,
install Node.js 18 or newer, then:

```bash
npm install -g pm2 serve@14
```

### 2. Database

```bash
PW=$(openssl rand -hex 24); echo "database password: $PW"
sudo -u postgres psql -c "CREATE ROLE solvor LOGIN PASSWORD '$PW'"
sudo -u postgres psql -c "CREATE DATABASE solvor OWNER solvor"
sudo -u postgres psql -d solvor -c "CREATE EXTENSION postgis"
```

The web app's database user owns the database, so the app creates its tables when it starts.
If you choose your own password, avoid `@ : / ?`, or write them URL-encoded in the database
URL (`@` becomes `%40`).

### 3. Code

```bash
mkdir -p ~/solvorgis/{config,data/datasets,data/files,www/downloads}
cd ~/solvorgis
git clone https://github.com/solvorlabs/SolvorGIS.git
```

While the repository is private, you need a GitHub access token or a deploy key to clone it.

### 4. Data set and release files

These are built on the development machine (Windows) and are not in git. From the repository
folder there:

```powershell
$ver = (Get-Content .build\datasets\solvor-delft\current).Trim()
tar -czf "$env:TEMP\solvor-data.tgz" -C .build\datasets\solvor-delft $ver
scp "$env:TEMP\solvor-data.tgz" user@your-vm:~/solvorgis/data/
scp -r dist\release\0.1.0 user@your-vm:~/solvorgis/www/downloads/
```

On the VM:

```bash
cd ~/solvorgis/data
tar -xzf solvor-data.tgz -C datasets && rm solvor-data.tgz
ls datasets                                   # note the data set version folder
ln -sfn ~/solvorgis/data/datasets/<version> datasets/current
```

### 5. Build

```bash
cd ~/solvorgis/SolvorGIS
pixi install --locked
pixi run pnpm install --frozen-lockfile
pixi run pnpm --filter @solvor/web run build          # web app  -> apps/web/dist
pixi run pnpm --filter @solvor/site build             # website  -> apps/site/dist
pixi run python scripts/solvor.py cargo build --release --locked -p solvor-web-api
```

The first Rust build takes 10–20 minutes. If a download times out or the Cairo build fails, see
[Troubleshooting](#troubleshooting).

**Optional: the routing engine.** It powers directions and drive-time areas on the example data
set. Directions elsewhere use an online service and work without it. The first build takes
about 30–40 minutes.

```bash
pixi install --locked -e routing
pixi run -e routing python workers/routing/build.py --jobs "$(nproc)"
```

### 6. Web app config

Create `~/solvorgis/config/production.toml`, replacing `/home/you` with your home folder:

```toml
environment = "production"

[api]
bind = "127.0.0.1:8080"
public_base_url = "https://trygis.solvor.co.in"
secure_cookies = true

[storage]
object_store = "file:///home/you/solvorgis/data/files"
database_url_env = "SOLVOR_DATABASE_URL"

[desktop]
update_checks = true
telemetry = false

[data]
dataset_dir = "/home/you/solvorgis/data/datasets/current"

[web]
static_dir = "/home/you/solvorgis/SolvorGIS/apps/web/dist"

[services]
allow_private_hosts = false

[jobs]
interactive_workers = 4
slow_workers = 2
```

### 7. pm2 apps

Create `~/solvorgis/ecosystem.config.cjs`. Set `ROOT` and the database password, then run
`chmod 600` on the file:

```js
const { execSync } = require("child_process");
const ROOT = "/home/you/solvorgis";
const REPO = `${ROOT}/SolvorGIS`;
const PIXI = `${REPO}/.pixi/envs/default`;
const DATABASE_URL = "postgres://solvor:PASSWORD@127.0.0.1:5432/solvor";

// Full path to serve's script, so pm2 runs it with its own Node (pm2's PATH can differ from yours).
const SERVE = execSync('realpath "$(command -v serve)"', { shell: "/bin/bash" }).toString().trim();
const serve = (name, port, dir) => ({
  name,
  script: SERVE,
  args: `--no-clipboard --no-port-switching -l tcp://127.0.0.1:${port} ${dir}`,
});

module.exports = {
  apps: [
    {
      name: "solvor-gis",
      script: `${REPO}/target/release/solvor-web-api`,
      interpreter: "none",
      cwd: ROOT,
      kill_timeout: 30000, // pm2 sends Ctrl+C first; the app finishes running requests
      env: {
        SOLVOR_ENV: "production",
        SOLVOR_CONFIG_DIR: `${ROOT}/config`,
        SOLVOR_DATABASE_URL: DATABASE_URL,
        LD_LIBRARY_PATH: `${PIXI}/lib`,
        GDAL_DATA: `${PIXI}/share/gdal`,
        PROJ_DATA: `${PIXI}/share/proj`,
        PROJ_NETWORK: "OFF",
        SOLVOR_ROUTING_WORKER: `${REPO}/workers/routing/dist/x86_64-unknown-linux-gnu/bin/solvor-routing-worker`,
        RUST_LOG: "info",
      },
    },
    serve("solvor-gis-site", 4321, `${REPO}/apps/site/dist`),
    serve("solvor-gis-downloads", 4322, `${ROOT}/www`), // answers /downloads/...
  ],
};
```

### 8. Start

```bash
cd ~/solvorgis
pm2 start ecosystem.config.cjs
pm2 save
pm2 startup                 # run the command it prints, so the apps start after a reboot
```

Check each process locally:

```bash
pm2 ls
curl -sS -o /dev/null -w "web app:   %{http_code}\n" http://127.0.0.1:8080/api/v1/catalog
curl -sS -o /dev/null -w "website:   %{http_code}\n" http://127.0.0.1:4321/
curl -sS -o /dev/null -w "downloads: %{http_code}\n" http://127.0.0.1:4322/downloads/0.1.0/release.json
```

All three should print `200`. The web app log should show `data set … verified` and
`listening on http://127.0.0.1:8080` (`pm2 logs solvor-gis`).

### 9. Cloudflare Tunnel

Add these rules to your tunnel's config (for example `/etc/cloudflared/config.yml`), above the
final catch-all rule. The `/downloads/` rule has to come before the website rule:

```yaml
ingress:
  - hostname: gis.solvor.co.in
    path: ^/downloads/
    service: http://localhost:4322
  - hostname: gis.solvor.co.in
    service: http://localhost:4321
  - hostname: trygis.solvor.co.in
    service: http://localhost:8080
  # ... your other rules ...
  - service: http_status:404
```

```bash
sudo cloudflared tunnel ingress validate
sudo systemctl restart cloudflared
```

**DNS:** in the Cloudflare dashboard, add a proxied `CNAME` record for each hostname, pointing to
`<tunnel-id>.cfargotunnel.com`. The tunnel ID is in the cloudflared log (`Starting tunnel
tunnelID=…`) and in the name of its credentials file. On a machine that has run `cloudflared tunnel
login` (it has `cert.pem`), `cloudflared tunnel route dns <tunnel> <hostname>` does the same.

**Check from outside:**

```bash
curl -sI https://gis.solvor.co.in/ | head -1
curl -sI https://gis.solvor.co.in/downloads/0.1.0/release.json | head -1
curl -s https://trygis.solvor.co.in/api/v1/catalog | head -c 120; echo
```

Then open the website, download the installer and compare its SHA-256 with the download page.
In the web app, create an account and open the example project.

---

## Updating

Pull the code and refresh the toolchains first:

```bash
cd ~/solvorgis/SolvorGIS
git pull
pixi install --locked
pixi run pnpm install --frozen-lockfile
```

Then rebuild only what changed:

| What changed | Commands |
| --- | --- |
| website | `pixi run pnpm --filter @solvor/site build && pm2 restart solvor-gis-site` |
| web app (UI) | `pixi run pnpm --filter @solvor/web run build`; the app serves the new files without a restart |
| server (Rust) | `pixi run python scripts/solvor.py cargo build --release --locked -p solvor-web-api && pm2 restart solvor-gis` |
| routing engine | `pixi run -e routing python workers/routing/build.py --jobs "$(nproc)" && pm2 restart solvor-gis` |
| data set | copy the new version folder into `data/datasets/`, point `datasets/current` at it, then `pm2 restart solvor-gis` |
| new release | copy `dist/release/<version>` to `www/downloads/`; on the build machine run `scripts/site_data.py` and commit, then pull and rebuild the website here |
| config or pm2 file | `pm2 restart solvor-gis --update-env` (or `pm2 delete <name>` and `pm2 start ecosystem.config.cjs --only <name>`) |

Database changes are applied automatically when the server starts, and they only add things, so
the previous server version still works with an updated database.

**Roll back:** `git checkout <previous commit>`, rebuild the affected part, and restart it.
Published release folders under `www/downloads/` are never changed in place; add new versions
next to them.

---

## Backups

```bash
pg_dump -Fc -h 127.0.0.1 -U solvor solvor > solvor-$(date +%F).dump        # asks for the password
tar -czf solvor-files-$(date +%F).tar.gz -C ~/solvorgis/data files
```

Keep copies off the VM. Back up `config/` and `ecosystem.config.cjs` too; the latter holds the
database password. The website, web app and downloads can be rebuilt or copied again.

---

## Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| `pixi install` fails: `Failed to download pmtiles` … `Operation timed out` | The VM can't reach `files.pythonhosted.org`. Test with `curl -4 -I https://files.pythonhosted.org/` and `curl -6 …`. If only IPv6 fails, prefer IPv4: `echo 'precedence ::ffff:0:0/96  100' \| sudo tee -a /etc/gai.conf`. If both fail, the host is blocked; the server doesn't need those Python packages, so drop them on the VM with `sed -i '/^\[pypi-dependencies\]/,/^$/d' pixi.toml && pixi install`. Undo with `git checkout pixi.toml pixi.lock` before the next `git pull`. |
| Rust build fails in `cairo-sys-rs`: `Package 'xproto', required by 'x11', not found` | `sudo apt install -y x11proto-dev`, then build again. |
| Browser shows Cloudflare `502 Bad gateway` | cloudflared can't reach the local port. `pm2 ls`, `pm2 logs <name> --lines 50 --nostream` and `sudo ss -ltnp \| grep -E ':(4321\|4322\|8080)\b'` show which process isn't listening. The rule's port in the tunnel config must match the pm2 port. |
| `serve` apps keep restarting or never listen | pm2 can't find `serve`. Check `command -v serve` (install with `npm install -g serve@14`) and keep the `realpath` lookup in `ecosystem.config.cjs`. |
| `ERR_SSL_VERSION_OR_CIPHER_MISMATCH` | The hostname is two levels deep; see **Hostnames** at the top. |
| Web app exits at start: `no data set` or `verify` errors | Check `dataset_dir` in `production.toml` and that `data/datasets/current` points at a complete data set folder. |
| Web app exits at start: database errors | Check the database URL (URL-encode special characters in the password) and that PostgreSQL runs: `systemctl status postgresql`. |
| Directions fail on the example project | The routing engine isn't built; see the optional step in **Build**. |
| Uploads over 100 MB fail | Cloudflare's free plan limits a single upload to 100 MB. Downloads aren't affected. |
| `cloudflared tunnel info` says `Cannot determine default origin certificate path` | That command needs `cert.pem` from `cloudflared tunnel login`. The tunnel runs fine without it; manage DNS in the dashboard. |

Logs: `pm2 logs <name>`, and `sudo journalctl -u cloudflared -n 100 --no-pager` for the tunnel.
