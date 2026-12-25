# Upgrade Guide

## Option 1: Dashboard Self-Updater (Recommended for Stable Releases)

When a newer stable release is signed with the key matching `deploy/release.pub`, the sidebar shows an **Update** badge.

1. Sign in as the panel admin (first registered user, or `OPENOXIDE_CURRENT_HOST_OWNER_ID`).
2. Review the changelog and confirm no deployment is currently running.
3. Click **Update Now**.

An external updater (separate systemd unit or Docker sidecar) verifies the Ed25519-signed manifest JWT, backs up SQLite, runs migrations, checks `/up`, and automatically rolls back if health checks fail. Connected agents are updated afterward with per-host results.

## Option 2: Re-run `install.sh`

Re-running `install.sh` upgrades in place while preserving `.env` and existing data:

```sh
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash
```

Existing Compose or binary installs remain in their current mode unless `--swarm` is explicitly passed (use `--migrate-from-compose` when moving data from Compose to Swarm).

## Option 3: Docker Compose Pull

```sh
docker compose pull
docker compose up -d
```

> **Note:** After a dashboard update that pins a local `openoxide-managed` image, `docker compose pull` will not pull that local tag. Re-run `install.sh --docker` to clear the pin.

## Rollback

- **Panel:** Restore the previous image tag (`dubeyanand/openoxide:vX.Y.Z`) or tarball, plus the pre-upgrade SQLite backup from `storage/app/updates/` or your S3 backup destination.
- **Host agent:** `openoxide agent:rollback <server>` restores the previous `*.prev` binary.
