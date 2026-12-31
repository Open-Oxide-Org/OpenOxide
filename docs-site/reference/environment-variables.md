# Environment Variables

Key variables verified from `.env.example`, `compose.yml`, `src/config/agent.rs`, `src/config/update.rs`, and `src/config/logs.rs`:

## Core Panel

| Variable | Default | Purpose |
| --- | --- | --- |
| `APP_NAME` | `OpenOxide` | Display name |
| `APP_ENV` | `local` / `production` | Runtime environment |
| `APP_KEY` | generated in Docker | Encryption key for secrets at rest & sessions |
| `APP_DEBUG` | `true` (example) / `false` (prod) | Debug mode |
| `APP_URL` | `http://localhost:8000` | Public panel URL |
| `DB_CONNECTION` | `sqlite` (prod) | Compiled driver is SQLite only (`postgres` in `.env.example`) |
| `DATABASE_URL` | `sqlite:///app/storage/database.sqlite` | Database connection URL |
| `PORT` | `8000` | Published HTTP port in `compose.yml` |
| `OPENOXIDE_LOG_DIR` | `storage/app/logs` | Directory for file-based logs |
| `OPENOXIDE_TRUST_PROXIES` | unset | Trusted reverse proxies for forwarded scheme/IP headers |

## Realtime (Reverb)

| Variable | Default | Purpose |
| --- | --- | --- |
| `BROADCAST_CONNECTION` | `log` / `reverb` | Broadcasting driver |
| `REVERB_APP_ID` / `REVERB_APP_KEY` / `REVERB_APP_SECRET` | set strong values | Reverb credentials (avoid `compose.yml` defaults in prod) |
| `REVERB_HOST` / `REVERB_PORT` / `REVERB_SCHEME` | `localhost` / `8080` / `http` | Public Reverb settings |

## Agent & Tunnel

| Variable | Default | Purpose |
| --- | --- | --- |
| `OPENOXIDE_PUBLIC_URL` | falls back to `APP_URL` | Address remote hosts reach the panel on |
| `OPENOXIDE_PUBLIC_IP` | auto-detected | Public IPv4 for domain validation |
| `OPENOXIDE_TUNNEL_LISTEN` | unset / `0.0.0.0:7443` (Docker) | Listener for outbound agent tunnels |
| `OPENOXIDE_TUNNEL_PORT` | `7443` | Published tunnel port |
| `OPENOXIDE_TUNNEL_PUBLIC` | derived | Explicit `host:port` remote hosts dial |
| `OPENOXIDE_AGENT_MTLS` | `true` | Require mutual TLS on agent links |
| `OPENOXIDE_AGENT_CA_DIR` | `storage/app/agent-ca` | Panel CA directory (private keys) |
| `OPENOXIDE_AGENT_ALLOW_SHELL` | `true` | Enable/disable browser root PTY terminal |
| `OPENOXIDE_AGENT_STALE_SECONDS` | `45` | Silence window before marking agent unreachable |
| `OPENOXIDE_AGENT_BOOT_GRACE_SECONDS` | `60` | Grace window after panel boot |
| `OPENOXIDE_AGENT_RECOVERY_WAIT_SECONDS` | `45` | Wait timeout during agent recovery |

## Retention, Timeouts & Updates

| Variable | Default | Purpose |
| --- | --- | --- |
| `OPENOXIDE_METRICS_RETENTION_DAYS` | `7` | Metric retention period |
| `OPENOXIDE_GEOIP_DOWNLOAD` | `true` | Download DB-IP's free country database for analytics |
| `OPENOXIDE_GEOIP_DB` | unset | Your own `.mmdb`, used instead of the download |
| `OPENOXIDE_AUDIT_LOG_RETENTION_DAYS` | `90` | Audit log retention (`0` keeps all) |
| `OPENOXIDE_DEPLOYMENT_RETENTION_DAYS` | `90` | Deployment history retention (`0` keeps all) |
| `DEPLOY_JOB_TIMEOUT_SECS` | `1800` | Max duration for a deploy job |
| `DEPLOY_RESTORE_TIMEOUT_SECS` | `60` | Timeout for restoring previous container |
| `SSH_SETUP_TIMEOUT_SECS` | `240` | Timeout for SSH phase of server setup |
| `AGENT_INSTALL_TIMEOUT_SECS` | `300` | Timeout for agent install phase |
| `AGENT_RECONNECT_TIMEOUT_SECS` | `90` | How long a panel update waits, for all hosts together, for agents to reconnect |
| `OPENOXIDE_UPDATE_MODE` | detected | `docker`, `binary`, or `off` |
| `OPENOXIDE_UPDATE_FEED` | unset | Custom signed manifest URL; replaces the Stable/Beta channel chosen in the dashboard |
| `OPENOXIDE_UPDATE_PUBLIC_KEY` | `deploy/release.pub` | Override Ed25519 signing public key |
