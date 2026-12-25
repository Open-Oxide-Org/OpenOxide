# Monitoring

OpenOxide provides live infrastructure visibility without requiring a separate observability stack:

## Server Metrics

- `openoxide-host` collects host CPU, memory, disk, load average (`load1`), uptime, and network RX/TX metrics via `GetServerMetrics` (every 15 seconds in background) and streams 1-second points via `StreamServerMetrics` while a viewer is subscribed to the server channel.
- Historical metrics are stored in `server_metrics` and pruned based on `OPENOXIDE_METRICS_RETENTION_DAYS` (default `7`).

## Container Stats

- Live per-container CPU and memory usage are collected via `StreamContainerStats` (over gRPC) or `containers::publish_over_ssh` (over SSH fallback) and pushed over Reverb WebSockets.

## Access-Log Analytics

- Per-service access-log analytics (with GeoIP via `maxminddb`) are synced via `POST /services/{service}/analytics/syncs` and displayed on each service page.
- A request's country comes from Cloudflare's `CF-IPCountry` header, otherwise from a GeoIP database. The panel downloads [DB-IP's free country database](https://db-ip.com) (CC BY 4.0) to `storage/app/geoip` on the first log sync and refreshes it monthly. Set `OPENOXIDE_GEOIP_DB` to use your own `.mmdb`, or `OPENOXIDE_GEOIP_DOWNLOAD=false` to turn the download off.
- Requests from private addresses (localhost, LAN, Docker networks) have no country. Docker's userland proxy hides the client address on some paths, such as IPv6 to an IPv4-only network; those count as private too.
- Countries are resolved as requests are ingested and client addresses are not stored, so requests ingested without a database stay `Unknown`.

## Notifications & Alerts

OpenOxide supports **12 verified notification channels** (`src/services/notification_providers.rs`):

- Slack
- Telegram
- Discord
- Lark
- SMTP
- Resend
- Gotify
- ntfy
- Mattermost
- Pushover
- Telnyx SMS
- Custom webhook

## Audit Log

Recorded user and system actions are viewable under `/audit-logs` with export (`/settings/audit/export`) and configurable retention (`OPENOXIDE_AUDIT_LOG_RETENTION_DAYS`, default `90`; set `0` to keep forever).
