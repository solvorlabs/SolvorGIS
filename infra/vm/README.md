# Single-VM deployment: website, downloads and web app

Everything for Solvor GIS runs on one Ubuntu 24.04 VM, behind Caddy:

| Address | What | Served from |
| --- | --- | --- |
| `https://gis.solvor.co.in/` | the website (Astro, `apps/site`) | `/srv/solvor/site/current` |
| `https://gis.solvor.co.in/downloads/` | installers, region and tool packs, checksums | `/srv/solvor/downloads/<version>/` |
| `https://app.gis.solvor.co.in/` | the web app and its API (`solvor-web-api`) | `127.0.0.1:8080`, PostgreSQL/PostGIS on the same VM |

**Status:** these files were written and checked on Windows. `production.toml` is parsed by a unit
test (`vm_config_parses`) and the upload archives are built by `deploy_vm.py --dry-run`.
They have **not yet been run on a real VM**, and the Linux build of the API is untested. Expect
to fix small things the first time, and check each step's output.

## Files

| File | Goes to | Purpose |
| --- | --- | --- |
| [setup.sh](setup.sh) | run once with sudo | installs PostgreSQL 16 + PostGIS 3 and Caddy; creates the `solvor` user, folders, database roles and secrets; installs the files below |
| [Caddyfile](Caddyfile) | `/etc/caddy/Caddyfile` | TLS (Let's Encrypt), cache rules, security headers, both sites |
| [production.toml](production.toml) | `/etc/solvor/production.toml` | API config: loopback bind, file store, quotas, job workers |
| [solvor-web-api.service](solvor-web-api.service) | `/etc/systemd/system/` | runs the API as `solvor` with a hardened sandbox |
| [deploy-api.sh](deploy-api.sh) | run with sudo for every API release | builds the API with pixi, migrates as the schema owner, grants the service account, switches `current`, restarts |
| [../../scripts/deploy_vm.py](../../scripts/deploy_vm.py) | run on Windows | uploads source, site, web app, data set and downloads over SSH |

## Before you start

1. **DNS:** A records for `gis.solvor.co.in`, `www.gis.solvor.co.in` and `app.gis.solvor.co.in`
   pointing at the VM's public IP.
2. **Firewall:** open TCP 80 and 443 to the VM (cloud security group and `ufw`). Caddy needs
   port 80 for the certificate challenge. Keep 5432 (PostgreSQL) closed; it listens on localhost.
3. **SSH** from this Windows machine works: `ssh you@your-vm` (Windows 11 includes OpenSSH).
4. **Space:** about 2 GB for the toolchains and build, 0.3 GB per release in `/downloads`, plus
   the region packs (see [docs/plans/region-packs.md](../../docs/plans/region-packs.md)).

## First deployment

**1. On Windows**, build the pieces:

```powershell
pixi run pnpm --filter @solvor/web run build
pixi run pnpm --filter @solvor/site build
pixi run python scripts/deploy_vm.py --dry-run all
```

The dry run builds every archive under `~\.solvor-build\deploy` and prints what it would run.

**2. Upload the source**, then set up the VM:

```powershell
pixi run python scripts/deploy_vm.py --host you@your-vm source
```

```bash
# on the VM
cd /opt/solvor/src
sudo bash infra/vm/setup.sh
sudo bash infra/vm/deploy-api.sh --with-routing   # first build: about 30-60 minutes
```

The repository is private for now, so `deploy_vm.py source` copies the working tree. Once the
repository is public you can `git clone https://github.com/solvorlabs/SolvorGIS /opt/solvor/src`
on the VM and `git pull` instead.

**3. Upload the rest:**

```powershell
pixi run python scripts/deploy_vm.py --host you@your-vm site web data downloads
```

**4. Check:**

```bash
curl -I https://gis.solvor.co.in/
curl -I https://gis.solvor.co.in/downloads/0.1.0/desktop/Solvor-GIS_0.1.0_x64-setup.exe
curl -s https://app.gis.solvor.co.in/api/v1/catalog | head -c 200
systemctl status solvor-web-api caddy postgresql --no-pager
```

Then open the website, download the installer and compare its SHA-256 with the download page.
In the web app, create an account and open the example project.

## Later releases

| Change | Command |
| --- | --- |
| website text or screenshots | build the site, then `deploy_vm.py --host … site` |
| web app | build it, then `deploy_vm.py --host … web` (the API serves it; no restart needed) |
| API | `deploy_vm.py --host … source`, then on the VM `sudo bash infra/vm/deploy-api.sh` |
| new release folder | `pixi run release`, then `scripts/site_data.py`, rebuild the site, then `deploy_vm.py --host … downloads site` |
| region pack | copy `packs/<region>/<version>/` into `/srv/solvor/downloads/packs/` (rsync resumes large files) |

Versioned folders are never overwritten, and `current` links switch only after a complete
copy. **Roll back** by pointing a `current` link at the previous folder:

```bash
ls /srv/solvor/site /srv/solvor/web /opt/solvor/releases
sudo ln -sfn /srv/solvor/site/<previous> /srv/solvor/site/current
sudo ln -sfn /opt/solvor/releases/<previous> /opt/solvor/current && sudo systemctl restart solvor-web-api
```

Migrations only add things, so the previous API works against a migrated database.

## Backups

Daily, as in [../staging/README.md](../staging/README.md#backup-and-restore). Keep the copies off the VM:

```bash
sudo -u postgres pg_dump -Fc solvor > /var/backups/solvor-$(date +%F).dump
sudo tar -czf /var/backups/solvor-files-$(date +%F).tar.gz -C /srv/solvor files
```

`/srv/solvor/downloads`, `site` and `web` can be rebuilt from the repository and release folders.
`/etc/solvor/solvor.env` and `/root/solvor-db.secrets` hold the secrets: back them up separately.

## Notes

- **Desktop updates:** the app checks the `endpoints` URL in
  `apps/desktop/src-tauri/tauri.conf.json` (currently GitHub Releases). To serve updates from this
  VM instead, set it to `https://gis.solvor.co.in/downloads/latest.json` and copy each release's
  `desktop/latest.json` there.
- **Monitoring:** `curl -H "Authorization: Bearer $SOLVOR_METRICS_TOKEN" http://127.0.0.1:8080/api/v1/metrics`
  on the VM. The alert rules in [../staging/alerts.yml](../staging/alerts.yml) apply unchanged.
- **Logs:** `journalctl -u solvor-web-api -f`; Caddy writes JSON logs to `/var/log/caddy/`.
- **Resources:** the API runs 4 interactive and 2 slow job workers (`production.toml`). On a
  32 GB, 16-core VM that leaves room for PostgreSQL and a region pack build. Pause pack builds
  if the web app gets busy.
