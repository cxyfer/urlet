# urlet deployment guide (/en/docs/deployment)

## 1. Requirements [#1-requirements]

| Item | Minimum | Recommended |
|------|---------|-------------|
| CPU | 1 vCPU | 2 vCPU |
| Memory | 128 MB | 256 MB |
| Disk | 100 MB + data | 1 GB |
| Docker | 24.x | Latest |
| Docker Compose | 2.24 (`!override` / `!reset` are used by the overlays) | Latest |

No external database, Redis or reverse proxy is needed; PostgreSQL is optional (§2.2). A single container can serve traffic on its own (putting a TLS terminator in front of it is recommended).

## 2. Quick start (HTTP) [#2-quick-start-http]

```bash
git clone https://github.com/cxyfer/urlet urlet && cd urlet
cp .env.example .env
```

Edit `.env`:

```ini
URLET_BASE_URL=http://localhost:8080      # public URL; use https:// once TLS is in front (§3)
URLET_PORT=8080                            # host port to publish (read by docker compose only)
URLET_ADMIN_EMAIL=admin@example.com
URLET_ADMIN_PASSWORD=<strong password>
URLET_REGISTRATION=invite                  # optional: open / invite / closed
```

> Keep the scheme of `URLET_BASE_URL` in step with how visitors actually reach the instance: an `https://` value makes urlet mark the session cookie `Secure`, so serving plain HTTP while `URLET_BASE_URL` says `https://` signs users out again immediately (§4, §12).

Start it:

```bash
docker compose up -d --build
docker compose logs -f urlet
```

Verify:

```bash
curl -fsS http://localhost:8080/health
docker compose exec urlet /usr/local/bin/urlet healthcheck
```

### 2.1 Prebuilt image [#21-prebuilt-image]

Every `v*` tag publishes a multi-arch image (`linux/amd64`, `linux/arm64`) to GHCR. To run a published release instead of building locally:

```bash
export URLET_IMAGE=ghcr.io/cxyfer/urlet:v1.3.0   # pin the release you want
docker compose -f docker-compose.yml -f docker-compose.image.yml up -d
```

- `URLET_IMAGE` defaults to `ghcr.io/cxyfer/urlet:latest`; pin an exact version in production rather than tracking `latest`. When you do use `latest`, run `docker compose -f docker-compose.yml -f docker-compose.image.yml pull` before `up -d` to fetch a newer release.
- The overlay removes the `build` section, so compose pulls the image and never falls back to a local Rust build.
- The package defaults to **private**. Either authenticate (`docker login ghcr.io` with a token that has `read:packages`) or make the package public under *Package settings → Change visibility*.
- The image runs as uid/gid `10001`, exactly like a locally built one, so the `/data` volume permissions are unchanged.

### 2.2 PostgreSQL instead of SQLite [#22-postgresql-instead-of-sqlite]

SQLite stays the default and needs nothing else. To keep the data in PostgreSQL 14 or newer instead, set `URLET_DATABASE_URL` to a `postgres://` or `postgresql://` URL; the same binary and image serve both, and migrations run at startup either way. The server must be built with ICU, as the official images, the Debian and Ubuntu packages and the major managed services are.

To run PostgreSQL next to urlet with docker compose, put a password in `.env` and add the overlay:

```bash
echo "URLET_POSTGRES_PASSWORD=$(openssl rand -hex 24)" >> .env
docker compose -f docker-compose.yml -f docker-compose.postgres.yml up -d --build
```

The overlay adds a `postgres:17-alpine` service with its own `urlet-postgres` volume, passes the password to urlet as `PGPASSWORD` rather than in the URL, and starts urlet only once the database reports healthy. It combines with the image and TLS overlays.

For a server you run elsewhere:

- **Role.** No superuser and no extension are needed. The role needs `CONNECT` on the database and `CREATE` on the schema it writes to, the first one in its `search_path` (`public` by default), where migrations create the tables, indexes, one ICU collation named `nocase`, and one trigger with its function. For example: `CREATE ROLE urlet LOGIN PASSWORD '…'; CREATE DATABASE urlet OWNER urlet;`.
- **Password.** Keep it out of the URL: the driver reads `PGPASSWORD` and `~/.pgpass`, and also `PGSSLMODE` and `PGSSLROOTCERT`. urlet never logs the URL with its password; the startup log shows the backend, host, port and database only.
- **TLS.** Set it in the URL, for example `postgres://urlet@db.example.com:5432/urlet?sslmode=verify-full&sslrootcert=/run/secrets/ca.pem`. The default, `sslmode=prefer`, silently falls back to plaintext, so use `verify-full` for any server that is not on the same host or private network.
- **Pooling.** Connect directly or through a session-mode pooler. PgBouncer in `transaction` mode is not supported: the migration lock is held for the session and the driver uses prepared statements.
- **One instance.** Run one urlet process per database. Rate limits and other in-process state are not shared, and uploaded stylesheets live on the local disk.
- **Persistent volumes.** `URLET_DATA_DIR` still holds `secret.key` and `URLET_THEMES_DIR` the uploaded stylesheets, so keep the `urlet-data` and `urlet-themes` volumes with PostgreSQL too.

Moving an existing SQLite instance to PostgreSQL is not supported: a new PostgreSQL deployment starts empty. Two behaviours differ slightly, because PostgreSQL compares case through ICU. Tag and group names that differ only in non-ASCII case or width, such as `Ä` and `ä`, count as the same name, and case-insensitive lists sort in ICU order rather than ASCII order.

## 3. Automatic HTTPS (Caddy) [#3-automatic-https-caddy]

```bash
export URLET_DOMAIN=s.example.com
docker compose -f docker-compose.yml -f docker-compose.tls.yml up -d --build
```

- Point the A/AAAA record for `s.example.com` at this host first; Caddy obtains and renews the certificate automatically.
- The overlay stops publishing the urlet port (it is only reachable inside the compose network) and sets `URLET_BASE_URL`, `URLET_SECURE_COOKIES=true` and `URLET_TRUST_PROXY=true` for you.
- Certificates live in the `urlet-caddy-data` volume.

If you already run Nginx or Traefik, reverse proxy to `127.0.0.1:8080` yourself and set:

```ini
URLET_BASE_URL=https://s.example.com
URLET_SECURE_COOKIES=true
URLET_TRUST_PROXY=true      # only when the proxy overwrites X-Real-IP and X-Forwarded-* (§10)
```

Section 10 has the Nginx and Traefik settings that make `URLET_TRUST_PROXY=true` safe, and explains why urlet must not be reachable except through the proxy.

## 4. Configuration reference [#4-configuration-reference]

| Variable | Default | Description |
|----------|---------|-------------|
| `URLET_BASE_URL` | `http://localhost:8080` | Public URL; used to build short links, for the CSRF same-origin check and to decide whether cookies are `Secure`. The host must be ASCII (punycode for IDN); IPv6 literals and underscore service names are accepted for the canonical host only |
| `URLET_DOMAINS` | Empty | Extra redirect-only hostnames, comma separated. Inserted as active on first boot; never overrides an existing status. Every domain must use the same http/https scheme as `URLET_BASE_URL` and needs DNS + TLS |
| `URLET_BIND` | `0.0.0.0:8080` | Listen address |
| `URLET_DATABASE_URL` | `sqlite:///data/urlet.db?mode=rwc` | Database: a `sqlite:` file, or a `postgres://` / `postgresql://` server (§2.2). Any other scheme stops startup |
| `URLET_DATA_DIR` | Directory holding the SQLite database; `data` with PostgreSQL (the image sets `/data`) | Where the auto-generated secret is written |
| `URLET_THEMES_DIR` | `<URLET_DATA_DIR>/themes` | Where uploaded theme stylesheets are stored. docker compose mounts the `urlet-themes` volume at `/data/themes` |
| `URLET_SECRET` | Auto-generated | HMAC secret (at least 16 characters, 32+ recommended; the generated one is 44 characters of base64); **changing it invalidates every session and unlock cookie and makes existing invite codes unreadable, though they still redeem** |
| `URLET_ADMIN_EMAIL` / `URLET_ADMIN_PASSWORD` | — | Create or promote the administrator at startup |
| `URLET_REGISTRATION` | Read from the settings table | Override the registration mode: `open` / `invite` / `closed`. `invite_only` is accepted as `invite` and `disabled`/`none` as `closed`; an unrecognised value falls back to `open` |
| `URLET_SECURE_COOKIES` | Derived from `BASE_URL` | Force the `Secure` cookie flag. The compose files always pass a value through (default `false`), so in Docker set it to `true` explicitly when you terminate TLS yourself; the TLS overlay does that for you |
| `URLET_TRUST_PROXY` | `false` | Trust `X-Real-IP`, `X-Forwarded-For` and `X-Forwarded-Proto` sent by the proxy (§10). Enable it only when a proxy you control overwrites them and is the only way to reach urlet |
| `URLET_SESSION_TTL_HOURS` | `168` | Session lifetime |
| `URLET_UNLOCK_TTL_MINUTES` | `30` | Lifetime of the short link unlock cookie |
| `URLET_DEFAULT_SLUG_LENGTH` | Read from the settings table | Override the generated slug length (4–16) |
| `URLET_CAPTCHA_PROVIDER` | `none` | Bot verification provider: `none` / `turnstile` / `recaptcha` |
| `URLET_CAPTCHA_SITE_KEY` | Empty | Public site key rendered into the widget |
| `URLET_CAPTCHA_SECRET_KEY` | Empty | Secret key used for server-side verification (server only; the admin UI never echoes it back) |
| `URLET_CAPTCHA_ON_REGISTER` | `false` | Apply bot verification to the registration form |
| `URLET_CAPTCHA_ON_LOGIN` | `false` | Apply bot verification to the sign-in form |
| `URLET_CAPTCHA_ON_CREATE` | `false` | Apply bot verification to the create-short-link form |
| `URLET_CAPTCHA_ALLOWED_HOSTNAMES` | Empty | Extra hostnames accepted in the provider's `hostname` response, comma-separated (up to 10); the host of `URLET_BASE_URL` is always accepted |
| `URLET_LOG` | `info` | tracing filter, for example `urlet=debug,tower=warn`. `RUST_LOG`, when set, takes precedence (the binary tries `EnvFilter::try_from_default_env` first) |
| `URLET_LOG_FORMAT` | `compact` | `compact` or `json` |
| `URLET_METRICS_ENABLED` | `false` | Enable the opt-in Prometheus scrape endpoint `GET /metrics` (returns `404` when disabled; host-agnostic when enabled) |
| `URLET_METRICS_TOKEN` | Empty | Optional bearer token (`Authorization: Bearer <token>`) protecting `GET /metrics`; verified in constant time and redacted from logs |
| `URLET_HEALTHCHECK_URL` | `http://127.0.0.1:<port>/health` | Target of `urlet healthcheck` |
| `TZ` | OS timezone (`UTC` in the image) | Server process timezone for guest calendar quotas and the landing-page clock, for example `Asia/Taipei`; read at startup. The clock is shown in designs with a server information strip (default Verdant and uploaded themes based on it). `landing_clock=utc` keeps the landing page from displaying the server time zone; `off` hides the clock. Docker Compose forwards it (`TZ: ${TZ:-UTC}`). Guest quotas always follow `TZ` |

Four further variables are read by the compose files, not by the urlet binary:

| Variable | Default | Description |
|----------|---------|-------------|
| `URLET_PORT` | `8080` | Host port that `docker-compose.yml` publishes (the container itself always listens on 8080) |
| `URLET_DOMAIN` | — | Domain the `docker-compose.tls.yml` overlay requests a certificate for; required by that overlay |
| `URLET_IMAGE` | `ghcr.io/cxyfer/urlet:latest` | Image used by the `docker-compose.image.yml` overlay (ignored without it) |
| `URLET_POSTGRES_PASSWORD` | — | Database password for the `docker-compose.postgres.yml` overlay, passed to urlet as `PGPASSWORD`; required by that overlay |

Instance-level settings (site name, registration mode, quota, default redirect type, analytics switch, click retention) are edited in **Admin → Settings**; they are stored in the database and take effect immediately. A non-empty environment variable always overrides the value stored there.

## 5. Multi-domain deployments [#5-multi-domain-deployments]

> **Upgrading from 1.2 or older:** back up the SQLite database first. The multi-domain migration (`0003_multi_domain`) rebuilds the `urls` table so the slug namespace becomes per domain; the migration is tested to preserve clicks, tags and daily stats, but a backup is the only rollback.

The canonical host keeps the application (`/`, `/app`, `/api/v1`). Extra domains are redirect-only: `/{slug}` and `/{slug}/unlock` work, `/` renders the theme-aware short landing page with the site tools, `/app` is redirected to the canonical host and `/api` returns 404. Each domain has its own slug namespace. The full design is in [`MULTI_DOMAIN.md`](/en/docs/multi-domain).

- Seed extra domains with `URLET_DOMAINS=go.example.com,links.example.com`, or add them from `/app/admin/domains`.
- Domains added in the admin UI start as `pending`. Point DNS at this instance, add the hostname to the Caddy site label (or your reverse proxy), verify `https://<domain>/health`, then press **Activate**.
- The canonical domain cannot be disabled or deleted. The current default domain must be replaced before it can be disabled or deleted. If `URLET_BASE_URL` changes, the previous canonical domain is demoted to ordinary admin management on the next boot (its links keep working) and the default moves to the new canonical domain when the old one held it.
- All domains must use the same scheme as `URLET_BASE_URL`; do not mix http and https domains.
- The reverse proxy must preserve the original `Host` header. `X-Forwarded-Host` is not trusted in this version.
- `URLET_DOMAINS` is insert-only: disabling a seeded domain in the UI survives a restart. When the variable is set, removing a hostname from it detaches that domain to ordinary admin management on the next boot (status, links and default are preserved); it is not deleted automatically. Docker Compose always passes the variable, so an empty `URLET_DOMAINS` is treated as an explicit empty list.

## 6. Bot verification (CAPTCHA) [#6-bot-verification-captcha]

urlet can require a CAPTCHA on the three public forms that create state: the web registration form, the web sign-in form, and the web create-short-link form. The JSON API endpoints `POST /api/v1/auth/register` and `POST /api/v1/auth/login` are covered as well; they take the widget token in the optional `captcha_token` field. `POST /api/v1/urls` is covered too, but only for session-cookie calls (the link-creation switch); a call carrying `Authorization: Bearer ur_...` stays exempt, so automation keeps working. Verification is disabled by default.

### Supported providers [#supported-providers]

| Provider | Value | Notes |
|----------|-------|-------|
| Disabled | `none` | Default. No widget is rendered and nothing is verified |
| Cloudflare Turnstile | `turnstile` | Privacy-friendly, free tier, usually invisible to the visitor |
| Google reCAPTCHA v2 | `recaptcha` | The "I'm not a robot" checkbox |

### Variables [#variables]

All seven `URLET_CAPTCHA_*` variables are listed in the [configuration reference](#4-configuration-reference). The shipped `docker-compose.yml` passes every one of them through, so setting them in `.env` is enough — no compose edit is needed.

Verification becomes active for a form only when **all four** conditions hold: the provider is not `none`, the site key is non-empty, the secret key is non-empty, and the matching `ON_*` switch (`URLET_CAPTCHA_ON_REGISTER`, `URLET_CAPTCHA_ON_LOGIN` or `URLET_CAPTCHA_ON_CREATE`) is `true`. Setting a provider without keys, or keys without a provider, silently leaves verification off.

Failure is **closed**: a missing, malformed, expired or already-used token — including a timeout or any non-2xx response from the provider — rejects the submission. On the web forms the visitor sees a validation error; `POST /api/v1/auth/register`, `POST /api/v1/auth/login` and a session-cookie `POST /api/v1/urls` return `400` with `error.code = "captcha_failed"` when the matching switch is enabled.

### Token hostname (deployments with several hostnames) [#token-hostname-deployments-with-several-hostnames]

Both providers report the hostname the token was solved on in the `siteverify` response, and urlet verifies it: the token must have been solved **on this instance**. The reported hostname must therefore equal the host of `URLET_BASE_URL`, or one of the extra hostnames listed in `URLET_CAPTCHA_ALLOWED_HOSTNAMES`. A response whose `hostname` is missing or empty is accepted — not every provider or widget configuration returns the field.

`URLET_CAPTCHA_ALLOWED_HOSTNAMES` takes a comma-separated list of bare hostnames: each item is trimmed and lowercased, empty items are dropped, and at most **10** items of 1–253 characters are kept. Entries must not contain whitespace, `/`, `:` or `@`. Leaving it empty means "only the host of `URLET_BASE_URL`", which is the right setting for the common single-domain deployment.

> **If your instance serves the forms on more than one hostname** (for example a short-link domain and a separate application domain, or an extra alias), list every one of those hostnames here. Tokens solved on a hostname that is neither the `URLET_BASE_URL` host nor on the list are rejected, which shows up as "the visitor solves the CAPTCHA but still cannot register or sign in". On a mismatch urlet logs a `WARN` line containing the reported hostname and the list of accepted candidates, which is the fastest way to find the missing entry.

### Getting the keys [#getting-the-keys]

**Cloudflare Turnstile**

1. Sign in to the Cloudflare dashboard and open **Turnstile**.
2. Choose **Add widget**, name it, and add the hostname(s) visitors will use to reach urlet (for example `s.example.com`; add `localhost` as well if you want to test locally).
3. Pick a widget mode (Managed is a good default) and create the widget.
4. Copy the **Site Key** and the **Secret Key**.

**Google reCAPTCHA v2**

1. Open the reCAPTCHA admin console and register a new site.
2. Select **reCAPTCHA v2** → **"I'm not a robot" Checkbox**.
3. Add the domain(s) of your instance.
4. Copy the **Site key** and the **Secret key**.

### Configuring it [#configuring-it]

In `.env` (docker compose):

```ini
URLET_CAPTCHA_PROVIDER=turnstile
URLET_CAPTCHA_SITE_KEY=0x4AAAAAAA...
URLET_CAPTCHA_SECRET_KEY=0x4AAAAAAA...
URLET_CAPTCHA_ON_REGISTER=true
URLET_CAPTCHA_ON_LOGIN=true
URLET_CAPTCHA_ON_CREATE=true
# Optional: extra hostnames whose tokens are accepted (comma-separated)
# URLET_CAPTCHA_ALLOWED_HOSTNAMES=www.example.com,alt.example.com
```

Then `docker compose up -d` to recreate the container.

The same values can be entered in the admin UI under **Admin → Settings**, which takes effect without a restart. The secret key is write-only there: the stored value is never displayed, and leaving the field blank keeps it as it is. Remember that a non-empty environment variable wins over the admin setting, so configure each value in exactly one place.

### `remoteip` behind a reverse proxy [#remoteip-behind-a-reverse-proxy]

Server-side verification sends the visitor's IP address as `remoteip` so the provider can score the request. urlet resolves that address exactly like the rate limiter does:

- `URLET_TRUST_PROXY=false` (the default) — the address is the direct peer, which is the proxy itself when one sits in front of urlet. Every visitor then looks like the same client to the provider, and only the token's own signals are used for scoring.
- `URLET_TRUST_PROXY=true` — `X-Real-IP` is preferred, falling back to the rightmost entry of `X-Forwarded-For`. The shipped `deploy/Caddyfile` sets `header_up X-Real-IP {remote_host}`, so Caddy passes the real visitor address.
- When no address can be determined, `remoteip` is omitted; both provider APIs treat it as optional, so verification still works.

Only enable `URLET_TRUST_PROXY` when the proxy is guaranteed to overwrite `X-Real-IP` / `X-Forwarded-For`; otherwise a client can forge its address and also evade the rate limits.

## 7. Data and backups [#7-data-and-backups]

All state lives in `/data`: the `urlet-data` volume holds the database and secret, and the `urlet-themes` volume (mounted at `/data/themes`) holds uploaded theme stylesheets:

```
/data/urlet.db          # main database
/data/urlet.db-wal      # write-ahead log
/data/urlet.db-shm
/data/secret.key         # auto-generated secret when URLET_SECRET is unset (0600)
/data/themes/*.css       # uploaded themes (urlet-themes volume)
```

### Backup [#backup]

SQLite runs in WAL mode, so copying the main file on its own can miss transactions that are still in the WAL. Two safe approaches:

**Option A (host has `sqlite3`, no downtime)**

```bash
VOL=$(docker volume inspect -f '{{ .Mountpoint }}' urlet-data)
sudo sqlite3 "$VOL/urlet.db" ".backup '/tmp/urlet-$(date +%F).db'"
mv /tmp/urlet-$(date +%F).db ./backups/
```

`.backup` uses the SQLite online backup API and produces a consistent snapshot.

**Option B (no `sqlite3`)**

```bash
docker compose stop urlet          # a clean shutdown checkpoints the WAL
docker run --rm -v urlet-data:/data -v "$PWD":/backup alpine \
  cp /data/urlet.db "/backup/urlet-$(date +%F).db"
docker compose start urlet
```

Do not forget `secret.key`: if you rely on the auto-generated secret, back it up (or switch to the `URLET_SECRET` environment variable), otherwise every session and unlock cookie is invalidated after a restore and existing invite codes can no longer be displayed (they still redeem). A data-directory backup contains both the database and that key, and invite codes are low-entropy, so treat the whole backup as sensitive.

Uploaded themes are split across two volumes: the database holds the catalogue row and metadata, while the CSS files live in `urlet-themes`. Back up both, otherwise a restore lists themes whose stylesheets return 404. For example:

```bash
docker run --rm -v urlet-themes:/themes -v "$PWD":/backup alpine \
  tar -czf "/backup/urlet-themes-$(date +%F).tar.gz" -C /themes .
```

Restore them with the same helper and fix ownership (`chown -R 10001:10001`).

### Restore [#restore]

```bash
docker compose down
docker run --rm -v urlet-data:/data -v "$PWD":/backup alpine \
  sh -c 'rm -f /data/urlet.db*; cp /backup/urlet-YYYY-MM-DD.db /data/urlet.db; chown 10001:10001 /data/urlet.db'
docker run --rm -v urlet-themes:/themes -v "$PWD":/backup alpine \
  sh -c 'rm -rf /themes/*; tar -xzf /backup/urlet-themes-YYYY-MM-DD.tar.gz -C /themes; chown -R 10001:10001 /themes'
docker compose up -d
```

### PostgreSQL [#postgresql]

With PostgreSQL the database is backed up with `pg_dump`, and `secret.key` and the uploaded themes still need the volume backups above. With the compose overlay, name the same files as when it was started:

```bash
docker compose -f docker-compose.yml -f docker-compose.postgres.yml exec -T postgres pg_dump -U urlet -Fc urlet > "./backups/urlet-$(date +%F).dump"
```

Restore with `pg_restore` while urlet is stopped, for example `docker compose -f docker-compose.yml -f docker-compose.postgres.yml exec -T postgres pg_restore -U urlet -d urlet --clean --if-exists < ./backups/urlet-YYYY-MM-DD.dump`. After upgrading the database server's operating system or ICU library, rebuild the indexes that use the `nocase` collation with `REINDEX DATABASE urlet;` and then `ALTER COLLATION nocase REFRESH VERSION;`, as PostgreSQL's collation version warning advises.

## 8. Upgrading [#8-upgrading]

```bash
git pull
docker compose up -d --build      # migrations are applied at startup
```

With a prebuilt image, change `URLET_IMAGE` to the new version and recreate the container:

```bash
export URLET_IMAGE=ghcr.io/cxyfer/urlet:v1.3.0
docker compose -f docker-compose.yml -f docker-compose.image.yml up -d
```

Migrations are forward-only additive files (`migrations/`), and applied files are checksum protected: editing one makes startup fail instead of silently diverging. Back up before upgrading. If a second urlet process starts against the same database while the first is still migrating, it waits for the lock instead of failing, gives up if a single step waits 120 seconds, and does not listen until migrations are done.

## 9. Storage and disk usage [#9-storage-and-disk-usage]

| Data | Growth |
|------|--------|
| `urls` | About 300 bytes per row |
| `clicks` | About 150 bytes per row (can be pruned with `click_retention_days`) |
| `url_daily_stats` | One row per short link per day |
| `audit_logs` | About 200 bytes per row, retained for 180 days |
| `sessions` | Removed within a day of expiring or being revoked |
| `login_attempts` | Retained for 30 days |

100,000 clicks take roughly 15 MB. If you never prune, set `click_retention_days`.

## 10. Reverse proxy notes [#10-reverse-proxy-notes]

- Always set `URLET_BASE_URL` to the URL users actually see, otherwise short links point at the wrong domain.
- Only enable `URLET_TRUST_PROXY` when the proxy is **guaranteed to overwrite** `X-Real-IP`. The application prefers `X-Real-IP` and only falls back to the rightmost entry of `X-Forwarded-For` when it is missing or not an IP address, so a proxy that leaves a client-supplied `X-Real-IP` untouched lets the forged value win even if its `X-Forwarded-For` is correct. The per-IP rate limits, the stored IP hash and the CAPTCHA `remoteip` all use that address, so a forged one lets a client evade the limits.
- Never expose urlet directly to the internet while `URLET_TRUST_PROXY=true`. Whoever can reach port 8080 without going through the proxy can send any `X-Real-IP` and be believed. Change the published port to `127.0.0.1:8080:8080` or firewall it so that only the proxy can connect; the TLS overlay already stops publishing it. With no proxy in front, leave `URLET_TRUST_PROXY=false`.
- `Host`, `X-Forwarded-For` and `X-Forwarded-Proto` must be forwarded; Caddy handles this automatically.
- Invite links carry the code in `?invite=`; reverse-proxy access logs that record query strings expose it. Restrict or redact those logs, or share the code instead.

### Nginx [#nginx]

Set `X-Real-IP` to `$remote_addr`. `proxy_set_header` replaces any header of the same name that the client sent, so the forged value never reaches urlet:

```nginx
server {
    listen 443 ssl;
    server_name s.example.com;
    # ssl_certificate and ssl_certificate_key go here

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_set_header Host $http_host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
    }
}
```

If Nginx itself sits behind another proxy or a CDN, `$remote_addr` is that proxy's address. Restore the visitor's address first with `ngx_http_realip_module` (`set_real_ip_from` limited to the upstream's addresses, plus `real_ip_header`), then keep `proxy_set_header X-Real-IP $remote_addr;`.

### Traefik [#traefik]

Traefik writes `X-Real-Ip` itself. On an entry point that does not trust the connecting address, which is the default, it deletes the `X-Real-Ip` and `X-Forwarded-*` headers the client sent and sets them from the connection, so no extra middleware is needed. Keep it that way:

- Do not set `forwardedHeaders.insecure: true` on an entry point that visitors reach directly.
- List only proxies you operate in `forwardedHeaders.trustedIPs`, because Traefik keeps the `X-Real-Ip` header it receives from a trusted address.
- When a CDN or load balancer in front of Traefik is trusted, that hop must overwrite `X-Real-IP` itself.

### Other proxies [#other-proxies]

Any other proxy has to do the equivalent: set `X-Real-IP` to the address of the peer that connected to it, replacing what the client sent, or remove `X-Real-IP` and append to `X-Forwarded-For` so that urlet falls back to the rightmost entry. The shipped `deploy/Caddyfile` does the first with `header_up X-Real-IP {remote_host}`.

## 11. Monitoring [#11-monitoring]

- Health check: `GET /health` (200 = healthy, 503 = database problem)
- The container ships a `HEALTHCHECK` that runs `urlet healthcheck` (the image needs no curl). Its start period is 150 seconds, long enough for a second process to wait out a migration lock (section 8), so a container that is waiting reports `starting` instead of `unhealthy`. If you override the health check, keep the start period at least that long
- Logs go to stdout; `URLET_LOG_FORMAT=json` pairs well with a collector such as Loki or CloudWatch
- Every request carries an `x-request-id` response header, and the same id is written to the log
- **Admin → Overview** in the admin UI shows the user count, short link count, total clicks and database size
- Prometheus metrics (opt-in): set `URLET_METRICS_ENABLED=true` to expose `GET /metrics` in Prometheus text exposition format 0.0.4 (`urlet_redirects_total`, `urlet_redirect_duration_seconds`, `urlet_http_requests_total`, `urlet_uptime_seconds`, `urlet_db_up`, `urlet_urls_active`, `urlet_urls_total`, and `urlet_users_total`). The route is host-agnostic so internal scrapers can hit the container IP or service name directly. Set `URLET_METRICS_TOKEN` to require `Authorization: Bearer <token>` on scrapes (or restrict `/metrics` at the reverse proxy).

## 12. Troubleshooting [#12-troubleshooting]

| Symptom | Cause and fix |
|---------|---------------|
| Startup fails with `URLET_DATABASE_URL (expected sqlite:, postgres:// or postgresql://)` | The URL uses another scheme, such as `mysql://` or a bare path; only SQLite and PostgreSQL are supported |
| PostgreSQL startup fails creating the `nocase` collation | The server was built without ICU, or the role lacks `CREATE` on its schema; use an ICU build and grant `CREATE` (§2.2) |
| PostgreSQL requests fail with 500 and `lock timeout` in the log | A write waited more than five seconds for another one, usually a long transaction run by hand against the same database; finish it, or look for a second urlet process on the same database |
| Startup fails with a migration checksum mismatch | A file in `migrations/` that was already applied has been edited; restore it or add a new migration instead |
| Signed out immediately after signing in | `URLET_BASE_URL` does not match the real URL, or `URLET_SECURE_COOKIES=true` while browsing over HTTP |
| Short links point at `http://localhost:8080` | `URLET_BASE_URL` is not set |
| `/health` returns 503 after the container starts | Volume permission problem: `/data` must be writable (the container runs as uid 10001) |
| Rate limits hit legitimate users (many users behind NAT) | Loosen the limits or switch those clients to API tokens; limits are counted per IP, and an IPv6 client counts as its /64 prefix, so users sharing one /64 share one allowance |
| Login returns 429 even with the correct password | The account is temporarily locked (30 failures within 15 minutes). Wait for the window to slide past, or run `sqlite3 /data/urlet.db "DELETE FROM login_attempts"` to clear it immediately |
| The CAPTCHA widget never appears | All four conditions must hold: a provider other than `none`, both keys, and the matching `ON_*` switch set to `true` |
| Every submission fails with `captcha_failed` | The secret key does not belong to the configured provider, the widget's hostname list does not include the domain users visit, or an API client forgot to send the widget token as `captcha_token` |
| The visitor solves the CAPTCHA but registration or sign-in still fails | The token was solved on a hostname that urlet does not accept: add it to `URLET_CAPTCHA_ALLOWED_HOSTNAMES` (the `WARN` log line names the reported hostname and the accepted candidates) |
| Want token access after forgetting the admin password | Resetting a password revokes every API token for that account (by design); create a new token afterwards |
| Forgot the admin password | The startup bootstrap runs only when **both** `URLET_ADMIN_EMAIL` and `URLET_ADMIN_PASSWORD` are non-empty, and for an account that already exists it merely promotes it to administrator — it does **not** change the password (the password is used only when the account does not exist yet). To recover, point `URLET_ADMIN_EMAIL` at another account you can still sign in to (any non-empty `URLET_ADMIN_PASSWORD` makes the bootstrap run), restart, and use that account; or overwrite the password hash directly with `sqlite3` |
| A short link expired and you want it back | Open `/app/urls/{id}` and extend it, or clear the expiry under "Edit settings"; the data was never deleted |
| Want to reuse a slug after deleting a short link | Deliberately not allowed (so old links cannot be hijacked); pick a new slug |

## 13. Security checklist [#13-security-checklist]

- [ ] `URLET_BASE_URL` uses `https://`
- [ ] `URLET_ADMIN_PASSWORD` is a strong password, changed at `/app/account` after the first sign-in
- [ ] `URLET_SECRET` is set (at least 32 random characters), or the auto-generated `secret.key` (0600) is backed up
- [ ] Only 80/443 are reachable from the internet. The base compose file publishes `${URLET_PORT:-8080}:8080` on every interface; the TLS overlay removes that publish, so use the overlay or firewall the port
- [ ] `URLET_TRUST_PROXY` matches the actual proxy behavior: it is `true` only when the proxy overwrites `X-Real-IP` and is the only way to reach urlet (§10)
- [ ] The registration mode is `invite` or `closed` (unless you really want open registration)
- [ ] `click_retention_days` and a backup schedule are planned
- [ ] A regular update routine exists (rebuild locally or pull a new `URLET_IMAGE` tag), with a backup before each upgrade
- [ ] Bot verification is enabled on registration and sign-in if the instance is reachable by the public internet
