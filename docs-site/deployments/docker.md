# Docker Deployment

OpenOxide builds and deploys container images directly on your managed server using Docker Engine (and Docker Swarm when enabled).

## Deploying a Prebuilt Image

1. Create a new **Service** inside a project environment.
2. Select an image source (public image or private image backed by a saved **Registry** credential).
3. Configure published ports, volume/bind/file mounts, restart policy (`unless-stopped`, `always`, `on-failure`, `no`), resource limits, log driver (`json-file`, `local`, `journald`, `syslog`, `none`), labels, and optional healthcheck.
4. Click **Deploy**.

## Docker Engine API & Exec Allow-List

On `openoxide-host`-managed servers, Docker operations run via:
- The validated `docker` subcommand allow-list in `crates/host_runner/src/capabilities/exec.rs` (39 subcommands, excluding `docker system`), or
- The local Docker Engine Unix socket (`/var/run/docker.sock` / `/run/docker.sock`) through `unix_http`.

When a server runs over SSH fallback, typed `oxos` builders execute commands over `russh`, and container terminals forward `/var/run/docker.sock` over SSH (requiring the SSH user to have Docker socket access and `sshd` stream-local forwarding enabled).

## Swarm Mode

Services with `deploy_mode = swarm` render a typed `SwarmPlan` (replicas, healthchecks, restart policies, resource limits/reservations, Docker configs for file mounts, and endpoint specs). Manage clusters from the **Swarm** overview page (`/swarm`).
