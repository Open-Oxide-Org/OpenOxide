# Screenshot Checklist

Store approved, sanitized screenshots in `docs/screenshots/` (referenced by `README.md` and `docs-site/`).

> **Rules:**
> - **Never** fabricate or mock product screenshots — capture them from a real running OpenOxide instance.
> - **Sanitize before committing:** hide or use disposable local test values for IP addresses, domains, API tokens, SSH keys, passwords, emails, S3 keys, and personal info.

## Existing Verified Assets

- [x] `docs/screenshots/architecture.png` — Stack architecture topology canvas
- [x] `docs/screenshots/architecture-rightclick-demo.gif` — Right-click context menu demo on topology canvas

## Needed Captures

- [ ] **Dashboard / Projects overview** (`docs/screenshots/dashboard.png`) — `Projects.tsx` with sample workspace, projects, and active status badges
- [ ] **Server management** (`docs/screenshots/servers.png`) — `Servers.tsx` showing connected `openoxide-host` / SSH server status and live metrics (use `127.0.0.1` or redacted hostnames)
- [ ] **Application deployment** (`docs/screenshots/deployment.png`) — `DeploymentShow.tsx` showing streaming build logs, status, and rollback action for a sample demo app
- [ ] **Container management** (`docs/screenshots/containers.png`) — Container list/logs/terminal panel on a demo server
- [ ] **Database management** (`docs/screenshots/database.png`) — Sample PostgreSQL/Redis service view (`ServiceShow.tsx`) with masked credentials
- [ ] **Infrastructure visualization & Traefik `/infra`** (`docs/screenshots/infra.png`) — `Infra.tsx` file browser/editor showing sanitized Traefik YAML config
- [ ] **Monitoring & Swarm overview** (`docs/screenshots/monitoring.png`, `docs/screenshots/swarm.png`) — Live CPU/RAM/disk metrics and `Swarm.tsx` node/service view
- [ ] **Backup management** (`docs/screenshots/backups.png`) — Service S3 backup schedule/history and `PanelBackup.tsx` view (no real bucket credentials or keys)
