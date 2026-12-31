# Troubleshooting

## Panel Healthcheck

Check the unauthenticated health endpoint:

```sh
curl -fsS http://127.0.0.1:8000/up
```

Inspect logs:

```sh
# Docker Compose
docker compose logs -f panel

# Binary / systemd
journalctl -u openoxide -f
```

## Agent Shows Disconnected / Falls Back to SSH

1. Check the `openoxide-host` service status on the managed server:
   ```sh
   systemctl status openoxide-host
   journalctl -u openoxide-host -n 100
   ```
2. Verify outbound TCP connectivity to the panel's tunnel port (`OPENOXIDE_TUNNEL_PORT` / `7443`) if the server is behind NAT.
3. Verify the host token hasn't drifted (rotate with `openoxide agent:token <server>` if needed).
4. Roll back a failed agent upgrade with `openoxide agent:rollback <server>`.

## Container Terminal Fails Over SSH

The SSH terminal uses Docker Engine exec forwarded over SSH (no raw `docker exec` fallback, to avoid orphaned processes on disconnect). Verify:
- The SSH user belongs to the `docker` group (or can access `/var/run/docker.sock`).
- `sshd` permits stream-local forwarding (`AllowStreamLocalForwarding yes`).
- Browser `Origin` header matches the `Host` header.

## Native Dev Fails to Connect to Database

`.env.example` defaults to `postgres`, while `Cargo.toml` compiles SQLite only. Set:

```dotenv
DB_CONNECTION=sqlite
DATABASE_URL=sqlite://storage/database.sqlite
```

## Windows Compilation Errors in `crates/host_runner`

`crates/host_runner` uses Unix-only APIs (`std::os::unix::process::CommandExt`, `libc::kill`). Use WSL2, Linux, or `compose.dev.yml` when building or testing the full workspace.

## In-App Updater Unavailable

- Updates require a verified Ed25519 public key in `deploy/release.pub` (or `OPENOXIDE_UPDATE_PUBLIC_KEY`).
- Updates cannot start while a deployment is actively running.
- Pre-release tags (e.g., `-rc.1`) are offered only on the **Beta** update channel, and only when signed.
