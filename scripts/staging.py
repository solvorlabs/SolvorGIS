"""Production-like staging stack on this machine, with checks and a backup/restore drill (release gate).

    pixi run python scripts/staging.py up          # database, migrations, versioned web build, API, TLS edge
    pixi run python scripts/staging.py check       # TLS, cache rules, isolation, least privilege, publish/revoke, alerts
    pixi run python scripts/staging.py drill       # backup, restore into a fresh database, verify every reference
    pixi run python scripts/staging.py down

What makes it production-like:
- a separate data plane: its own PostgreSQL cluster (port 54339), database and object store, never
  the development ones;
- least-privilege credentials: a schema owner that runs migrations (`solvor-web-api migrate`) and a
  service account with data rights only (no DDL), random passwords kept outside the repository
  (~/.solvor-build/staging/secrets.json);
- immutable, versioned web artifacts (web/<version>/, never overwritten) served by the API;
- TLS at the edge (Caddy, pinned and checksum-verified) with HSTS and CDN cache rules: immutable
  hashed assets and versioned data, public maps cacheable for 60 s (the revocation window);
- metrics for alerting behind a monitoring token, with the rules in infra/staging/alerts.yml.

A cloud deployment replaces Caddy's local CA with an ACME certificate, puts a CDN in front with
the same cache rules, and runs the same `migrate` step and service account; see infra/staging/README.md.
Writes .build/evidence/release/staging.json.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import secrets
import shutil
import signal
import subprocess
import sys
import time
import urllib.request
import zipfile
from pathlib import Path

import requests

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests" / "gates" / "core"))
from toolenv import BUILD_ROOT, ROOT, sha256_file  # noqa: E402
import postgis_native  # noqa: E402

S = BUILD_ROOT / "staging"
PG_PORT = 54339
API_PORT = 8781
RESTORE_API_PORT = 8782
EDGE = "https://localhost:8443"
DB = "solvor_staging"
EVIDENCE = ROOT / ".build" / "evidence" / "release" / "staging.json"
CADDY_PIN = json.loads((ROOT / "infra" / "staging" / "caddy.pin.json").read_text(encoding="utf-8"))


# ------------------------------------------------------------------ helpers

def secrets_file() -> dict:
    p = S / "secrets.json"
    if not p.exists():
        S.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps({k: secrets.token_urlsafe(24) for k in ("admin", "migrator", "app", "metrics")}), encoding="utf-8")
    return json.loads(p.read_text(encoding="utf-8"))


def pg(exe: str, *args: str, password: str, check: bool = True, **kw) -> subprocess.CompletedProcess:
    root = postgis_native.pg_root()
    env = dict(os.environ, PGPASSWORD=password, PATH=os.pathsep.join([str(root / "bin"), os.environ.get("PATH", "")]))
    return subprocess.run([str(root / "bin" / f"{exe}.exe"), *args], env=env, check=check, **kw)


def psql(sql: str, *, user: str, password: str, db: str = DB, check: bool = True) -> subprocess.CompletedProcess:
    return pg("psql", "-h", "127.0.0.1", "-p", str(PG_PORT), "-U", user, "-d", db, "-v", "ON_ERROR_STOP=1", "-tAc", sql,
              password=password, check=check, capture_output=True, text=True)


def url(user: str, password: str, db: str = DB) -> str:
    return f"postgres://{user}:{password}@127.0.0.1:{PG_PORT}/{db}"


def native_env() -> dict:
    from nativeenv import native_env as ne  # type: ignore

    return ne()


def api_exe() -> Path:
    exe = ROOT / "target" / "release" / "solvor-web-api.exe"
    if not exe.exists():
        raise SystemExit(f"build the API first: {exe}")
    return exe


def caddy_exe() -> Path:
    d = S / "caddy" / CADDY_PIN["version"]
    exe = d / "caddy.exe"
    if exe.exists():
        return exe
    d.mkdir(parents=True, exist_ok=True)
    z = d / "caddy.zip"
    print(f"downloading Caddy {CADDY_PIN['version']}", flush=True)
    with urllib.request.urlopen(CADDY_PIN["url"], timeout=300) as r, open(z, "wb") as f:
        shutil.copyfileobj(r, f, 1 << 20)
    h = hashlib.sha512(z.read_bytes()).hexdigest()
    if h != CADDY_PIN["sha512"]:
        z.unlink()
        raise SystemExit("Caddy download does not match its pinned SHA-512")
    with zipfile.ZipFile(z) as zz:
        zz.extract("caddy.exe", d)
    z.unlink()
    return exe


def start_detached(args: list[str], env: dict, log: Path, pidfile: Path) -> int:
    log.parent.mkdir(parents=True, exist_ok=True)
    flags = subprocess.CREATE_NEW_PROCESS_GROUP | subprocess.DETACHED_PROCESS if sys.platform == "win32" else 0
    with open(log, "ab") as out:
        p = subprocess.Popen(args, env=env, stdout=out, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                             creationflags=flags, cwd=str(ROOT))
    pidfile.write_text(str(p.pid), encoding="utf-8")
    return p.pid


def stop_pid(pidfile: Path) -> None:
    if not pidfile.exists():
        return
    pid = int(pidfile.read_text(encoding="utf-8").strip() or 0)
    if pid:
        if sys.platform == "win32":
            subprocess.run(["taskkill", "/PID", str(pid), "/T", "/F"], capture_output=True)
        else:
            os.kill(pid, signal.SIGTERM)
    pidfile.unlink(missing_ok=True)


def wait_http(u: str, verify: str | bool = True, timeout: float = 90) -> None:
    t0 = time.time()
    while time.time() - t0 < timeout:
        try:
            if requests.get(u, timeout=3, verify=verify).status_code < 500:
                return
        except requests.RequestException:
            pass
        time.sleep(1)
    raise SystemExit(f"{u} did not come up")


def root_ca() -> str:
    p = S / "caddy-data" / "caddy" / "pki" / "authorities" / "local" / "root.crt"
    return str(p)


def dataset_dir() -> Path:
    base = ROOT / ".build" / "datasets" / "solvor-delft"
    return base / (base / "current").read_text(encoding="utf-8").strip()


# ------------------------------------------------------------------ up / down

def web_artifact() -> Path:
    """Copy the built web app into an immutable, versioned folder (never overwritten)."""
    dist = ROOT / "apps" / "web" / "dist"
    if not (dist / "index.html").exists():
        raise SystemExit("build the web app first: pnpm --filter @solvor/web run build")
    files = sorted(p for p in dist.rglob("*") if p.is_file())
    digest = hashlib.sha256("".join(f"{p.relative_to(dist).as_posix()}:{sha256_file(p)}" for p in files).encode()).hexdigest()[:12]
    target = S / "web" / digest
    if not target.exists():
        tmp = S / "web" / f".{digest}.tmp"
        shutil.rmtree(tmp, ignore_errors=True)
        shutil.copytree(dist, tmp)
        tmp.rename(target)
        for p in target.rglob("*"):
            if p.is_file():
                p.chmod(0o444)
    (S / "web" / "current").write_text(digest + "\n", encoding="utf-8")
    return target


def write_config(dirname: str, port: int, files: Path, web: Path) -> Path:
    d = S / dirname
    d.mkdir(parents=True, exist_ok=True)
    cfg = f"""# Generated by scripts/staging.py: production-like staging on this machine.
environment = "staging"

[api]
bind = "127.0.0.1:{port}"
public_base_url = "{EDGE}"
secure_cookies = true

[storage]
object_store = "file://{files.as_posix()}"
database_url_env = "SOLVOR_DATABASE_URL"

[desktop]
update_checks = true
telemetry = false

[data]
dataset_dir = "{dataset_dir().as_posix()}"

[web]
static_dir = "{web.as_posix()}"

[services]
allow_private_hosts = false
"""
    (d / "staging.toml").write_text(cfg, encoding="utf-8")
    return d


def start_api(config_dir: Path, db_url: str, port: int, name: str) -> None:
    sec = secrets_file()
    env = native_env()
    env.update(SOLVOR_ENV="staging", SOLVOR_CONFIG_DIR=str(config_dir), SOLVOR_DATABASE_URL=db_url,
               SOLVOR_SKIP_MIGRATIONS="1", SOLVOR_METRICS_TOKEN=sec["metrics"])
    worker = ROOT / "workers" / "routing" / "dist" / "x86_64-pc-windows-msvc" / "bin" / "solvor-routing-worker.exe"
    if worker.exists():
        env["SOLVOR_ROUTING_WORKER"] = str(worker)
    start_detached([str(api_exe())], env, S / "logs" / f"{name}.log", S / f"{name}.pid")
    wait_http(f"http://127.0.0.1:{port}/api/v1/catalog")


def ensure_cluster() -> None:
    sec = secrets_file()
    data = S / "pgdata"
    if not (data / "PG_VERSION").exists():
        pw = S / "pwfile"
        pw.write_text(sec["admin"] + "\n", encoding="utf-8")
        try:
            pg("initdb", "-D", str(data), "-U", "staging_admin", f"--pwfile={pw}", "-A", "scram-sha-256", "-E", "UTF8", "--locale=C",
               password=sec["admin"], capture_output=True)
        finally:
            pw.unlink(missing_ok=True)
    if pg("pg_ctl", "status", "-D", str(data), password=sec["admin"], check=False, capture_output=True).returncode != 0:
        pg("pg_ctl", "start", "-D", str(data), "-l", str(S / "logs" / "postgres.log"), "-w", "-t", "60",
           "-o", f"-p {PG_PORT} -c listen_addresses=127.0.0.1", password=sec["admin"],
           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def create_database(name: str) -> None:
    """Database owned by the schema owner, PostGIS installed by the admin, data rights for the app."""
    sec = secrets_file()
    adm = dict(user="staging_admin", password=sec["admin"], db="postgres")
    for role, pw in (("solvor_migrator", sec["migrator"]), ("solvor_app", sec["app"])):
        if psql(f"SELECT 1 FROM pg_roles WHERE rolname = '{role}'", **adm).stdout.strip() != "1":
            psql(f"CREATE ROLE {role} LOGIN PASSWORD '{pw}' NOSUPERUSER NOCREATEDB NOCREATEROLE", **adm)
    if psql(f"SELECT 1 FROM pg_database WHERE datname = '{name}'", **adm).stdout.strip() != "1":
        psql(f"CREATE DATABASE {name} OWNER solvor_migrator", **adm)
    a = dict(user="staging_admin", password=sec["admin"], db=name)
    psql("CREATE EXTENSION IF NOT EXISTS postgis", **a)
    psql(f"REVOKE ALL ON DATABASE {name} FROM PUBLIC; GRANT CONNECT ON DATABASE {name} TO solvor_app; "
         "REVOKE CREATE ON SCHEMA public FROM PUBLIC; ALTER SCHEMA public OWNER TO solvor_migrator", **a)


def grant_app(name: str) -> None:
    """Data rights for the service account, granted by the administrator (it can grant on tables of
    any owner; future tables of the schema owner get the same rights)."""
    sec = secrets_file()
    a = dict(user="staging_admin", password=sec["admin"], db=name)
    # Core tables (public): data rights only. The userdata schema holds one table per imported
    # dataset, created at run time by the service, so it may create tables there (and only there).
    psql("GRANT USAGE ON SCHEMA public TO solvor_app; "
         "GRANT USAGE, CREATE ON SCHEMA userdata TO solvor_app; "
         "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO solvor_app; "
         "GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO solvor_app; "
         "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA userdata TO solvor_app; "
         "GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA userdata TO solvor_app; "
         "ALTER DEFAULT PRIVILEGES FOR ROLE solvor_migrator IN SCHEMA public GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO solvor_app; "
         "ALTER DEFAULT PRIVILEGES FOR ROLE solvor_migrator IN SCHEMA public GRANT USAGE, SELECT ON SEQUENCES TO solvor_app", **a)


def migrate(name: str) -> None:
    sec = secrets_file()
    env = native_env()
    env["SOLVOR_MIGRATION_DATABASE_URL"] = url("solvor_migrator", sec["migrator"], name)
    subprocess.run([str(api_exe()), "migrate"], env=env, check=True, cwd=str(ROOT))
    grant_app(name)


def up() -> dict:
    sec = secrets_file()
    (S / "logs").mkdir(parents=True, exist_ok=True)
    ensure_cluster()
    create_database(DB)
    migrate(DB)
    web = web_artifact()
    files = S / "files"
    files.mkdir(parents=True, exist_ok=True)
    stop_pid(S / "api.pid")
    start_api(write_config("config", API_PORT, files, web), url("solvor_app", sec["app"]), API_PORT, "api")
    caddyfile = (ROOT / "infra" / "staging" / "Caddyfile.template").read_text(encoding="utf-8")
    caddyfile = (caddyfile.replace("{{HOST}}", "localhost").replace("{{PORT}}", "8443")
                 .replace("{{UPSTREAM}}", f"127.0.0.1:{API_PORT}").replace("{{LOG}}", (S / "logs" / "edge.log").as_posix()))
    (S / "Caddyfile").write_text(caddyfile, encoding="utf-8")
    stop_pid(S / "caddy.pid")
    env = dict(os.environ, XDG_DATA_HOME=str(S / "caddy-data"), XDG_CONFIG_HOME=str(S / "caddy-config"))
    start_detached([str(caddy_exe()), "run", "--config", str(S / "Caddyfile"), "--adapter", "caddyfile"], env,
                   S / "logs" / "caddy.log", S / "caddy.pid")
    for _ in range(60):
        if Path(root_ca()).exists():
            break
        time.sleep(1)
    wait_http(f"{EDGE}/api/v1/catalog", verify=root_ca())
    info = {"edge": EDGE, "api": f"http://127.0.0.1:{API_PORT}", "web": web.name, "database": DB, "pgPort": PG_PORT,
            "caddy": CADDY_PIN["version"], "rootCa": root_ca()}
    print(json.dumps(info, indent=1))
    return info


def down() -> None:
    sec = secrets_file()
    for n in ("caddy", "api", "api-restore"):
        stop_pid(S / f"{n}.pid")
    data = S / "pgdata"
    if (data / "PG_VERSION").exists():
        pg("pg_ctl", "stop", "-D", str(data), "-m", "fast", "-w", password=sec["admin"], check=False, capture_output=True)
    print("staging stopped")


# ------------------------------------------------------------------ check

def session(base: str, verify: str | bool) -> requests.Session:
    s = requests.Session()
    s.verify = verify
    s.headers["X-Solvor-Request"] = "1"
    return s


def register(base: str, verify: str | bool) -> tuple[requests.Session, dict]:
    s = session(base, verify)
    creds = {"email": f"staging-{secrets.token_hex(4)}@example.test", "password": secrets.token_urlsafe(16)}
    r = s.post(f"{base}/api/v1/auth/register", json=creds, timeout=30)
    assert r.status_code == 201, r.text
    return s, creds


def example_project() -> dict:
    return json.loads((ROOT / "packages" / "contracts" / "examples" / "project.example.json").read_text(encoding="utf-8"))


def parse_metrics(text: str) -> dict[str, float]:
    out: dict[str, float] = {}
    for line in text.splitlines():
        if line.startswith("#") or not line.strip():
            continue
        name, _, value = line.rpartition(" ")
        out[name] = float(value)
    return out


def alerts(before: dict[str, float], after: dict[str, float]) -> list[dict]:
    """The thresholds of infra/staging/alerts.yml, evaluated on two scrapes."""
    def total(m: dict, prefix: str) -> float:
        return sum(v for k, v in m.items() if k.startswith(prefix))
    d_all = total(after, "solvor_http_responses_total") - total(before, "solvor_http_responses_total")
    d_5xx = after.get('solvor_http_responses_total{class="5xx"}', 0) - before.get('solvor_http_responses_total{class="5xx"}', 0)
    rules = [
        ("ApiErrorRateHigh", (d_5xx / d_all) if d_all else 0.0, 0.02),
        ("StaleJobLeases", after.get("solvor_jobs_stale_leases", 0), 0),
        ("JobQueueOld", after.get("solvor_jobs_oldest_queued_seconds", 0), 600),
        ("UpstreamThrottling", after.get("solvor_upstream_throttled_total", 0) - before.get("solvor_upstream_throttled_total", 0), 20),
        ("DownloadErrors", after.get("solvor_download_errors_total", 0) - before.get("solvor_download_errors_total", 0), 10),
        ("StorageGrowthFast", after.get("solvor_storage_bytes", 0) - before.get("solvor_storage_bytes", 0), 5e9),
        ("DatabaseLarge", after.get("solvor_database_bytes", 0), 50e9),
    ]
    return [{"alert": n, "value": round(v, 6), "threshold": t, "firing": v > t} for n, v, t in rules]


def check() -> dict:
    sec = secrets_file()
    ca = root_ca()
    res: dict = {"checks": {}}
    c = res["checks"]
    tok = {"Authorization": f"Bearer {sec['metrics']}"}
    m0 = parse_metrics(requests.get(f"{EDGE}/api/v1/metrics", headers=tok, verify=ca, timeout=30).text)

    # TLS with the edge certificate, security headers, no server banner, plain HTTP refused at the edge.
    r = requests.get(f"{EDGE}/", verify=ca, timeout=30)
    c["tls"] = r.status_code == 200 and r.url.startswith("https://")
    c["hsts"] = "max-age=31536000" in r.headers.get("Strict-Transport-Security", "")
    c["securityHeaders"] = r.headers.get("X-Content-Type-Options") == "nosniff" and r.headers.get("X-Frame-Options") == "DENY"
    c["noServerBanner"] = "Server" not in r.headers
    # A request for another host name is not answered with the app.
    try:
        other = requests.get(f"{EDGE}/", verify=False, timeout=10, headers={"Host": "other.example"})
        c["unknownHostNotServed"] = "Solvor" not in other.text
    except requests.RequestException:
        c["unknownHostNotServed"] = True
    # Cache rules: immutable hashed assets, versioned data, private API.
    asset = next((p for p in r.text.split('"') if p.startswith("/assets/") and p.endswith(".js")), None)
    a = requests.get(f"{EDGE}{asset}", verify=ca, timeout=30) if asset else None
    c["assetsImmutable"] = bool(a and "immutable" in a.headers.get("Cache-Control", ""))
    cat = requests.get(f"{EDGE}/api/v1/catalog", verify=ca, timeout=30).json()
    glyph = f"/data/{cat['id']}/{cat['version']}/glyphs/Noto%20Sans%20Regular/0-255.pbf"
    g = requests.get(f"{EDGE}{glyph}", verify=ca, timeout=30)
    c["dataImmutable"] = g.status_code == 200 and "immutable" in g.headers.get("Cache-Control", "")
    c["webVersioned"] = (S / "web" / (S / "web" / "current").read_text(encoding="utf-8").strip() / "index.html").exists()

    # Accounts are isolated through the edge.
    alice, alice_creds = register(EDGE, ca)
    bob, _ = register(EDGE, ca)
    p = alice.post(f"{EDGE}/api/v1/projects", json={"document": example_project()}, timeout=30).json()
    pid = p["id"]
    c["isolation"] = bob.get(f"{EDGE}/api/v1/projects/{pid}", timeout=30).status_code == 404
    c["cookieSecure"] = all(ck.secure for ck in alice.cookies)

    # User data in the object store (a working copy of a public layer), for the drill.
    wc = alice.post(f"{EDGE}/api/v1/projects/{pid}/datasets/copy-public", json={"logicalId": "osm.water"}, timeout=300)
    c["userDataWritten"] = wc.status_code in (200, 201)
    dsid = (wc.json().get("dataset") or wc.json()).get("id") if wc.ok else None
    feats = None
    if dsid:
        g = alice.get(f"{EDGE}/api/v1/projects/{pid}/datasets/{dsid}/geojson", timeout=120)
        feats = len(g.json().get("features", [])) if g.ok else None
    c["userDataReadable"] = bool(feats)
    # A raster upload: stored as a file in the object store (a blob), not in the database.
    tif = ROOT / "fixtures" / "small" / "raster" / "worldpop_delft_2025.tif"
    with open(tif, "rb") as fh:
        up = alice.post(f"{EDGE}/api/v1/uploads", files={"files": (tif.name, fh, "image/tiff")}, timeout=120).json()
    key = ((up.get("report") or {}).get("rasters") or [{}])[0].get("key")
    imp = alice.post(f"{EDGE}/api/v1/projects/{pid}/datasets/import", json={"uploadId": up.get("uploadId"), "key": key}, timeout=120)
    rid = ((imp.json().get("dataset") or {}).get("id")) if imp.ok else None
    v = alice.get(f"{EDGE}/api/v1/projects/{pid}/datasets/{rid}/value", params={"lon": 4.3571, "lat": 52.0116}, timeout=60) if rid else None
    c["rasterStored"] = bool(rid and v is not None and v.ok)
    res["userData"] = {"projectId": pid, "dataset": dsid, "features": feats, "raster": rid,
                       "rasterValue": v.json() if v is not None and v.ok else None, "creds": alice_creds}

    # Publish → public map cacheable for at most 60 s → unpublish → gone, not cacheable.
    pub = alice.post(f"{EDGE}/api/v1/projects/{pid}/publications", json={"revision": p["revision"], "consent": True, "title": "Staging check"}, timeout=60)
    token = pub.json().get("token")
    pm = requests.get(f"{EDGE}/api/v1/public/{token}", verify=ca, timeout=30)
    c["publicMapCacheable60s"] = pm.status_code == 200 and pm.headers.get("Cache-Control") == "public, max-age=60"
    alice.delete(f"{EDGE}/api/v1/publications/{token}", timeout=30)
    gone = requests.get(f"{EDGE}/api/v1/public/{token}", verify=ca, timeout=30)
    c["unpublishGoneNoStore"] = gone.status_code == 410 and gone.headers.get("Cache-Control") == "no-store"
    res["revocationWindowSeconds"] = 60

    # Least privilege: the service account cannot change the schema.
    ddl = psql("CREATE TABLE intruder (x int)", user="solvor_app", password=sec["app"], check=False)
    drop = psql("DROP TABLE projects", user="solvor_app", password=sec["app"], check=False)
    c["serviceAccountNoDdl"] = ddl.returncode != 0 and drop.returncode != 0 and "permission denied" in (ddl.stderr + drop.stderr)
    sup = psql("SELECT rolsuper FROM pg_roles WHERE rolname = current_user", user="solvor_app", password=sec["app"]).stdout.strip()
    c["serviceAccountNotSuperuser"] = sup == "f"
    # Metrics: only with the token; alert thresholds evaluated.
    c["metricsNeedToken"] = requests.get(f"{EDGE}/api/v1/metrics", verify=ca, timeout=30).status_code == 401
    m1 = parse_metrics(requests.get(f"{EDGE}/api/v1/metrics", headers=tok, verify=ca, timeout=30).text)
    res["alerts"] = alerts(m0, m1)
    c["noAlertFiring"] = not any(a["firing"] for a in res["alerts"])
    res["passed"] = all(c.values())
    print(json.dumps(res, indent=1))
    return res


# ------------------------------------------------------------------ backup / restore drill

def backup() -> Path:
    sec = secrets_file()
    stamp = time.strftime("%Y%m%dT%H%M%S")
    d = S / "backups" / stamp
    d.mkdir(parents=True, exist_ok=True)
    # Backups run as the database administrator (the backup operator): the service account owns the
    # per-dataset tables, which the schema owner cannot read.
    pg("pg_dump", "-h", "127.0.0.1", "-p", str(PG_PORT), "-U", "staging_admin", "-d", DB, "-Fc", "-f", str(d / "db.dump"),
       password=sec["admin"])
    shutil.copytree(S / "files", d / "files")
    files = sorted(p for p in (d / "files").rglob("*") if p.is_file())
    manifest = {"createdAt": stamp, "database": DB, "dbDumpSha256": sha256_file(d / "db.dump"),
                "files": len(files), "bytes": sum(p.stat().st_size for p in files)}
    (d / "manifest.json").write_text(json.dumps(manifest, indent=1), encoding="utf-8")
    return d


def drill(check_result: dict | None) -> dict:
    """Back up, restore into a fresh database and object store, then verify with a second API."""
    sec = secrets_file()
    t0 = time.time()
    b = backup()
    name = "solvor_restore"
    adm = dict(user="staging_admin", password=sec["admin"], db="postgres")
    psql(f"DROP DATABASE IF EXISTS {name} WITH (FORCE)", **adm)
    create_database(name)
    # The extension belongs to the admin and already exists in the fresh database: restore everything else.
    toc = pg("pg_restore", "-l", str(b / "db.dump"), password=sec["admin"], capture_output=True, text=True).stdout
    lst = b / "restore.list"
    lst.write_text(chr(10).join(x for x in toc.splitlines() if " EXTENSION " not in x), encoding="utf-8")
    # As the administrator, keeping the original owners (schema owner for core tables, service account
    # for dataset tables), so the restored service has exactly the rights it had.
    r = pg("pg_restore", "-h", "127.0.0.1", "-p", str(PG_PORT), "-U", "staging_admin", "-d", name,
           "--exit-on-error", "-1", "-L", str(lst), str(b / "db.dump"), password=sec["admin"], check=False, capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"restore failed: {r.stderr[-600:]}")
    # Owners and grants come back from the backup itself.
    files = S / "files-restore"
    shutil.rmtree(files, ignore_errors=True)
    shutil.copytree(b / "files", files)
    web = S / "web" / (S / "web" / "current").read_text(encoding="utf-8").strip()
    stop_pid(S / "api-restore.pid")
    start_api(write_config("config-restore", RESTORE_API_PORT, files, web), url("solvor_app", sec["app"], name), RESTORE_API_PORT, "api-restore")
    base = f"http://127.0.0.1:{RESTORE_API_PORT}"
    out: dict = {"backup": b.name, "manifest": json.loads((b / "manifest.json").read_text(encoding="utf-8"))}
    # Same rows in both databases.
    tables = ["users", "projects", "project_revisions", "publications", "solvor_datasets", "solvor_blobs", "jobs"]
    counts = {}
    for t in tables:
        q = f"SELECT count(*) FROM {t}"
        a = psql(q, user="solvor_migrator", password=sec["migrator"], check=False)
        r = psql(q, user="solvor_migrator", password=sec["migrator"], db=name, check=False)
        if a.returncode == 0:
            counts[t] = [int(a.stdout.strip()), int(r.stdout.strip() or -1)]
    out["rowCounts"] = counts
    out["rowsMatch"] = all(x == y for x, y in counts.values())
    # Every stored blob is present in the restored object store.
    blobs = psql("SELECT sha256 FROM solvor_blobs", user="solvor_migrator", password=sec["migrator"], db=name, check=False)
    names = {p.name for p in files.rglob("*") if p.is_file()}
    shas = blobs.stdout.split() if blobs.returncode == 0 else []
    missing = [x for x in shas if x not in names]
    out["blobs"] = len(shas)
    out["missingAssets"] = missing
    # The original account signs in to the restored service and reads its layer back.
    ud = (check_result or {}).get("userData") or {}
    if ud.get("dataset"):
        rs = session(base, False)
        login = rs.post(f"{base}/api/v1/auth/login", json=ud["creds"], timeout=30)
        # The session cookie is Secure; this check talks to the restored API over loopback HTTP.
        rs.headers["Cookie"] = "; ".join(f"{k}={v}" for k, v in login.cookies.items())
        proj = rs.get(f"{base}/api/v1/projects/{ud['projectId']}", timeout=30)
        g = rs.get(f"{base}/api/v1/projects/{ud['projectId']}/datasets/{ud['dataset']}/geojson", timeout=120)
        out["restoredLogin"] = login.status_code == 200 and proj.status_code == 200
        out["restoredFeatures"] = len(g.json().get("features", [])) if g.ok else None
        rv = rs.get(f"{base}/api/v1/projects/{ud['projectId']}/datasets/{ud['raster']}/value", params={"lon": 4.3571, "lat": 52.0116}, timeout=60) if ud.get("raster") else None
        out["restoredRasterValue"] = rv.json() if rv is not None and rv.ok else None
        out["restoredDataMatches"] = out["restoredFeatures"] == ud.get("features") and out["restoredRasterValue"] == ud.get("rasterValue")
    else:
        out["restoredDataMatches"] = False
    s, _ = register(base, False)
    out["restoredApiServes"] = s.get(f"{base}/api/v1/catalog", timeout=30).status_code == 200
    stop_pid(S / "api-restore.pid")
    psql(f"DROP DATABASE IF EXISTS {name} WITH (FORCE)", **adm)
    shutil.rmtree(files, ignore_errors=True)
    out["seconds"] = round(time.time() - t0, 1)
    out["passed"] = out["rowsMatch"] and not missing and out["manifest"]["files"] > 0 and out["restoredApiServes"] and out["restoredDataMatches"]
    print(json.dumps(out, indent=1))
    return out


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("action", choices=["up", "down", "check", "drill", "all"])
    a = ap.parse_args()
    if a.action == "up":
        up()
    elif a.action == "down":
        down()
    elif a.action == "check":
        check()
    elif a.action == "drill":
        drill(None)
    else:
        info = up()
        chk = check()
        dr = drill(chk)
        EVIDENCE.parent.mkdir(parents=True, exist_ok=True)
        ok = chk["passed"] and dr["passed"]
        chk.get("userData", {}).pop("creds", None)  # throwaway test account: never written to evidence
        EVIDENCE.write_text(json.dumps({"generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "stack": info, "check": chk,
                                        "drill": dr, "passed": ok}, indent=1) + "\n", encoding="utf-8")
        print(f"staging {'PASSED' if ok else 'FAILED'}; evidence {EVIDENCE.relative_to(ROOT).as_posix()}")
        return 0 if ok else 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
