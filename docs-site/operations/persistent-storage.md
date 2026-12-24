# Persistent Storage

## Panel Storage Layout

All persistent control-panel state lives under `storage/` (mounted as the `openoxide_storage` volume in Compose or `openoxide-storage` in Swarm):

| Path | Contents | Notes |
| --- | --- | --- |
| `storage/database.sqlite` (+ `-wal`, `-shm`) | Primary SQLite database | Back up before upgrades |
| `storage/app-key` | Generated `APP_KEY` (when unset in env) | Required to decrypt stored secrets |
| `storage/app/agent-ca/` | Panel root CA & private keys | **Sensitive** — signs agent mTLS certificates |
| `storage/app/agent/` | Staged `openoxide-host` and `wasm_monitor` binaries | Restaged on container upgrade |
| `storage/app/logs/` | File-based logs (`OPENOXIDE_LOG_DIR`) | Deploy, setup, command, schedule, and backup logs |
| `storage/app/updates/` | Updater journal, pre-update DB backups, staged releases | Same filesystem as DB |

## Application Storage (Mounts)

Services support three mount types (`src/services/deploy/options.rs`):

- **Named Docker volume** (validated with `is_volume_name()` so names cannot be interpreted as host paths or mount options)
- **Bind mount** (read-write or read-only host path)
- **File mount** (written under `/opt/openoxide/mounts/<service>/<id>` for standalone Docker, or materialized as a Docker Swarm config for Swarm services)
