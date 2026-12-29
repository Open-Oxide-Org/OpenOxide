# System Requirements

> **Transparency note:** Reproducible baseline resource benchmarks are scheduled in Month 1 of the project roadmap. Do not rely on unverified numeric RAM/CPU claims.

## Control Panel Host

- **OS:** Linux (`x86_64` for prebuilt Docker Hub image; `x86_64` or `aarch64` for binary mode when released)
- **Runtime:**
  - **Swarm / Compose mode:** Docker Engine with Compose plugin
  - **Binary mode:** `systemd`, `curl`, `tar`
- **Database:** SQLite (bundled; only compiled database driver in current builds)
- **Network ports:**
  - `8000/tcp` — Panel HTTP UI, `/api/v1`, proxied Reverb WebSocket, and terminal WebSocket
  - `7443/udp` — `iroh` listener that `openoxide-host` dials (hosts fall back to the relay when it is closed)
- **Persistent storage:** Writable volume/directory for `storage/` (SQLite DB, file logs, `private/agent-identity/`, `app-key`, staged agent binaries)

## Managed Servers

- **OS:** Linux with `systemd` (required for `openoxide-host` service)
- **Runtime:** Docker Engine
- **SSH access:** Required for initial bootstrap (`Setup Server`), local host onboarding, and fallback when the agent is disconnected
- **Optional:** `rclone` (installed automatically during server setup when available) for S3-compatible backups

## Local Development (Building from Source)

- **Rust:** `1.99`+ (edition `2024`) with `rustfmt` and `clippy`
- **Node.js:** `>=22.18.0` (or `>=24.11.0` / `>=26.0.0`) with npm
- **Linux / WSL2 / Docker:** Required to compile/test `crates/host_runner` (uses Unix APIs)
- **Optional agent cross-build:** `rustup target add x86_64-unknown-linux-musl wasm32-unknown-unknown` and `musl-tools` / C compiler
