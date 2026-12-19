# Server Management

OpenOxide manages Linux servers through `ServerExecutor` (`src/services/server_executor.rs`), supporting both single-host Docker and Docker Swarm clusters.

## Adding & Bootstrapping a Server

1. Add or generate an SSH key under **SSH Keys** (`/ssh-keys`). Private keys are encrypted at rest via `laravel::crypt::Encrypted<String>`.
2. Open **Servers** (`/servers`), enter the host, SSH port, username, and select the SSH key.
3. Run **Test Connection** to probe OS and Docker status.
4. Click **Setup Server** to:
   - Install prerequisites (`curl`, `ca-certificates`, `git`, `ssh`, and `rclone` when available).
   - Install and enable Docker Engine if missing.
   - Add non-root SSH users to the `docker` group when `sudo` is used.
   - Upload the SHA-256-verified `openoxide-host` agent binary, provision mTLS certificates from `agent-ca/`, and start the `openoxide-host` systemd service.

## Transport Modes

Each server has a configurable transport mode:
- **`Auto` (default):** Uses `openoxide-host` over mTLS gRPC when live, falling back to SSH (`oxos` + `russh`) if offline.
- **`Agent`:** Requires a live gRPC agent connection; fails explicitly if disconnected.
- **`Ssh`:** Always routes commands over SSH.

## Docker Swarm & Proxy Management

- Open **Swarm** (`/swarm`) to view cluster status, sync snapshots, inspect join tokens, join/update/remove nodes, and manage Raft roles.
- Open **Infra** (`/infra`) to browse and edit Traefik configuration files on each server, apply changes, start/stop/restart Traefik, and inspect logs.
- Open the browser terminal (`/ws/terminal`) for an interactive PTY on the host or inside a container (controlled by `OPENOXIDE_AGENT_ALLOW_SHELL`).
