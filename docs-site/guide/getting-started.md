# Getting Started

OpenOxide is an early-stage (`0.x`, currently `v0.1.20`), Apache 2.0–licensed self-hosted deployment platform written in Rust.

## What You Will Need

- A Linux host for the control panel (Docker Swarm, Docker Compose, or `systemd` binary mode)
- One or more Linux servers with Docker Engine (or the local host, which `install.sh` can configure automatically)
- Open TCP port `8000` (panel HTTP/WebSocket) and optionally `7443` (outbound mTLS tunnel for NAT'd servers)

## High-Level Flow

1. **Install the panel** using [Installation](/guide/installation).
2. **Create the first admin account** at `http://<your-host>:8000` (public registration closes automatically once the first account exists).
3. **Add or verify a server** under **Servers** (see [Server Management](/operations/server-management) and [Remote Agent Setup](/operations/remote-agent)).
4. **Create a Project and Environment**, then deploy your [first application](/deployments/first-app).
5. **Configure backups & monitoring** under **Destinations**, **Backups**, and **Notifications**.

See [System Requirements](/guide/system-requirements) and [Configuration](/guide/configuration) for details.
