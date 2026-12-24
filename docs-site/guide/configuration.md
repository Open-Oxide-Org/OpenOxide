# Configuration

OpenOxide is configured via environment variables (typically stored in `.env` next to `compose.yml` or in `/opt/openoxide/.env` for binary installs).

## Database Configuration

Current releases compile **SQLite only** (`features = ["database-sqlite", "s3", "reverb"]` in `Cargo.toml`):

```dotenv
DB_CONNECTION=sqlite
DATABASE_URL=sqlite:///app/storage/database.sqlite   # container
# or for native dev:
# DATABASE_URL=sqlite://storage/database.sqlite
```

> Note: `.env.example` currently still lists `postgres` as its default. Override it to `sqlite` when developing natively.

## Public URL & Reverse Proxy Headers

- `APP_URL`: Public base URL of the panel (e.g., `http://<host>:8000`).
- `OPENOXIDE_PUBLIC_URL`: Overrides `APP_URL` when remote hosts reach the panel at a different address.
- `OPENOXIDE_TRUST_PROXIES`: Comma-separated trusted proxy CIDRs/addresses so redirects, HSTS, and Inertia history encryption preserve `https` behind a reverse proxy.
- Note: `src/app.rs` currently configures `trust_hosts(["*"])` so the panel answers by IP, localhost, or domain.

## Realtime (Reverb) & Tunnel Ports

- Inside the production container, `serve:all` runs Reverb on loopback `127.0.0.1:8080` and proxies WebSockets through the main panel port (`8000`).
- `OPENOXIDE_TUNNEL_LISTEN=0.0.0.0:7443` enables the mTLS gRPC dial-out tunnel listener for managed servers behind NAT.
- `OPENOXIDE_TUNNEL_PUBLIC` sets the `host:port` that remote agents dial if it differs from `OPENOXIDE_PUBLIC_URL` + tunnel port.

## Security Defaults

- `APP_KEY`: Generated automatically and persisted to `storage/app-key` by `docker/prod/entrypoint.sh` if unset. Never lose this key — it decrypts stored secrets.
- `REVERB_APP_KEY` / `REVERB_APP_SECRET`: Always set strong random values in `.env` (do not rely on fallback defaults in `compose.yml`).
- `OPENOXIDE_AGENT_MTLS`: Defaults to `true`. Do not disable outside isolated local testing.
- `OPENOXIDE_AGENT_ALLOW_SHELL`: Defaults to `true`. Set to `false` if browser PTY root shells are not needed.

See [Environment Variables](/reference/environment-variables) for the complete reference table.
