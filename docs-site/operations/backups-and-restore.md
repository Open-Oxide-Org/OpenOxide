# Backups and Restoration

OpenOxide provides two backup flows: **service/database backups** and **control-panel backups**.

## Service & Database Backups (S3 via `rclone`)

1. Configure an S3-compatible **Destination** under **Destinations** (`/destinations`).
   - Access keys and secret access keys are stored encrypted.
   - Enable **Encryption** (`encryption_enabled` + `encryption_key`) to encrypt new backups before they leave the server. Keep the encryption key stored safely — older encrypted backups remain readable as long as the key is kept.
2. On a service, add a **Backup** configuration with schedule and target destination.
3. Run a backup manually (`POST /service-backups/{id}/run`) or wait for the scheduled job (`jobs::service_backup`).
4. List objects (`GET /service-backups/{id}/objects`) and trigger a restore (`POST /service-backups/{id}/restores`).

Secret redaction (`Destination::redact`) scrubs `access_key`, `secret_access_key`, and encryption passphrase from command output.

## Panel Backups

Configure panel backups under **Settings → Panel Backup** (`/settings/panel-backup`).

`src/services/panel_backup.rs`:
1. Takes a consistent snapshot of `database.sqlite` (and `-wal`) under the database write lock.
2. Creates `panel.tar.gz` excluding `./logs`, `./app/logs`, `./app/updates`, `./app/agent`, `./app/panel-backups`, and `./app-key`.
3. Writes `APP_KEY` as `app.key` (mode `0600`) inside the archive when provided.

> **Important security warning:** Panel backup archives bundle `app.key` and do **not** exclude `storage/app/agent-ca/`. Always upload panel backups only to an encrypted, access-restricted destination. See [Security](/reference/security) and `docs/security-audit.md`.
