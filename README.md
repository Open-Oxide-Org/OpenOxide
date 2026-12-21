<div align="center">

<img src="docs/assets/openoxide-banner.svg" alt="OpenOxide banner" width="100%" />

<br />

# OpenOxide

**OpenOxide — A lightweight, Rust-powered, open-source self-hosted deployment platform.**

Deploy applications, Compose/Swarm stacks, and databases to your own Linux servers, and manage DNS, TLS certificates, secrets, backups, notifications, and live infrastructure from a single panel.

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE.md)
[![Latest Release](https://img.shields.io/github/v/release/ananddub/openoxide)](https://github.com/ananddub/openoxide/releases)
[![GitHub Stars](https://img.shields.io/github/stars/ananddub/openoxide?style=flat)](https://github.com/ananddub/openoxide/stargazers)
[![GitHub Forks](https://img.shields.io/github/forks/ananddub/openoxide?style=flat)](https://github.com/ananddub/openoxide/network/members)
[![CI](https://github.com/ananddub/openoxide/actions/workflows/ci.yml/badge.svg)](https://github.com/ananddub/openoxide/actions/workflows/ci.yml)

[Repository](https://github.com/ananddub/openoxide) ·
[Architecture](ARCHITECTURE.md) ·
[Roadmap](ROADMAP.md) ·
[Contributing](CONTRIBUTING.md) ·
[Security](SECURITY.md) ·
[Funding](FUNDING.md)

</div>

> **Project status:** OpenOxide is early-stage (`0.x`, currently `v0.1.20`). It is under active development and is not yet labeled production-ready. A hosted marketing website, public documentation domain, and community chat server are not yet live — links will be added here only once active and verified.
>
> **CI badge note:** The CI badge targets `.github/workflows/ci.yml`, which is added in this branch and becomes active once merged to `master`.

---

## Overview

OpenOxide is a self-hosted Platform as a Service (PaaS) built on [Laravel for Rust](https://laravel.com/rust/docs) with an Inertia v3 + React 19 + TypeScript + Tailwind frontend. It manages remote servers through a static Rust host agent (`openoxide-host`) communicating over mTLS gRPC (direct or dial-out tunnel on port `7443`), with SSH (`oxos` + `russh`) as bootstrap and fallback.

## Supported Platforms

| Component | Supported Platforms & Modes |
| --- | --- |
| **Control panel (Docker Swarm / Compose)** | Linux (`x86_64` prebuilt image; `docker compose` / Swarm) |
| **Control panel (binary + systemd)** | Linux with `systemd` (`x86_64` and `aarch64` tarballs when built for that arch) |
| **Managed servers (`openoxide-host`)** | Linux with `systemd` (`x86_64` / `aarch64` static `musl` binary) |
| **SSH fallback** | Linux servers reachable via SSH with Docker installed |
| **Local development** | Linux, macOS, or Windows (use WSL2 / `compose.dev.yml` for `crates/host_runner`, which uses Unix APIs) |

## Verified Key Features

Every feature listed below is implemented in this repository:

| Area | Verified Capabilities |
| --- | --- |
| **Single-process panel** | Web server, queue worker, scheduler, and Reverb WebSocket server run together via `serve:all`. |
| **Hybrid remote transport** | `ServerExecutor` routes commands over mTLS gRPC (direct or outbound NAT-friendly tunnel `:7443`) to `openoxide-host`, with SSH (`oxos` + `russh`) bootstrap and fallback. |
| **Typed remote builders** | Remote OS, Docker, Git, rclone, archive, and systemd operations go through typed builders in `crates/os` and `crates/builder` instead of hand-assembled shell strings. |
| **Applications & builders** | Source types including Git repositories and archive **Drop** uploads; 6 builders: Dockerfile, Nixpacks, Railpack, Heroku buildpacks, Paketo buildpacks, and static sites. Deploy logs, rollbacks, and webhooks for GitHub, GitLab, Gitea, and Bitbucket. |
| **Stacks & orchestration** | Docker Compose and Docker Swarm stacks, Swarm overview, node management, join tokens, scaling, Raft role auto-heal, cached snapshots, and realtime Swarm operations. |
| **Databases** | Managed PostgreSQL, MySQL, MariaDB, MongoDB, Redis, and libSQL services. |
| **Workspaces & RBAC** | Multi-workspace support with member roles, invitations, workspace switching, photos, starring, and workspace-scoped unique names. |
| **Projects & environments** | Group services into projects and environments with encrypted per-environment variables. |
| **Templates, Git & registries** | One-click service templates, Git providers (including GitLab/Gitea OAuth and GitHub App manifest flow), container registries, and tags. |
| **DNS management** | 7 verified providers: Cloudflare, Route 53, OVH, Porkbun, Hostinger, Infomaniak, and Spaceship (zones, records, sync, batch edits). |
| **Web proxy & TLS** | Per-server Traefik management, typed Traefik configuration, `/infra` file browser/editor, and certificate management (issue, install, regenerate). |
| **Secrets & SSH keys** | Encrypted secret storage (`laravel::crypt::Encrypted<T>`), Vault provider integration, and SSH key management. |
| **Backups & schedules** | Service backups to S3-compatible destinations (with optional encryption and secret redaction), panel backup archives, and scoped cron schedules with run history and cancellation. |
| **Observability & terminal** | Live server metrics, per-container stats, access-log analytics (with GeoIP), audit log with export and retention pruning, and browser PTY terminal (gRPC shell or SSH PTY fallback). |
| **Notifications** | 12 channels: Slack, Telegram, Discord, Lark, SMTP, Resend, Gotify, ntfy, Mattermost, Pushover, Telnyx SMS, and custom webhooks. |
| **API & signed updates** | `/api/v1` REST endpoints with SHA-256 hashed bearer tokens; Ed25519-signed release manifests verified against `deploy/release.pub` with external updater rollback. |

## Screenshots

Only verified screenshots captured from the repository are shown below. See the [screenshot checklist](docs/screenshots/CHECKLIST.md) for upcoming captures.

![OpenOxide stack architecture topology canvas showing services, domains, volume backups, and schedules](docs/screenshots/architecture.png)
*Stack architecture topology canvas showing services, domains, volume backups, and schedules.*

![Right-click menu on the architecture canvas opening logs and a terminal](docs/screenshots/architecture-rightclick-demo.gif)
*Right-clicking a service node on the topology canvas to open logs or a terminal.*

## Quick Installation Guide

### One-line install (Docker Swarm default)

```sh
curl -sSL https://raw.githubusercontent.com/ananddub/openoxide/master/install.sh | bash
```

Alternative modes:

```sh
# Plain Docker Compose
curl -sSL https://raw.githubusercontent.com/ananddub/openoxide/master/install.sh | bash -s -- --docker

# Release binary as a systemd service
curl -sSL https://raw.githubusercontent.com/ananddub/openoxide/master/install.sh | bash -s -- --binary
```

Options can be passed as environment variables (e.g., `PORT=9000`, `OPENOXIDE_VERSION=v0.1.20`, `OPENOXIDE_INSTALL_MODE=swarm|docker|binary`). Re-running `install.sh` upgrades an existing installation in place and preserves `.env` and data. Open the printed URL (default `http://<your-ip>:8000`) to register the initial administrator account (registration closes automatically after the first account is created).

### From a local checkout

```sh
git clone https://github.com/ananddub/openoxide.git
cd openoxide
./install.sh --docker          # pulls the prebuilt image (never builds from source)
# or:
docker compose up -d           # panel on http://localhost:8000
```

See [docs-site/](docs-site/) and [RELEASE.md](RELEASE.md) for configuration, updates, and rollback instructions.

## Minimum System Requirements

No formal benchmarked hardware minimums have been published yet. Baseline practical requirements for running the panel and development stack:

- **Control panel (production container):** Linux host with Docker (`docker compose` or Swarm), persistent volume for SQLite + `storage/`, open TCP ports `8000` (panel HTTP/WebSocket) and `7443` (optional agent tunnel).
- **Managed server:** Linux host with `systemd` (for `openoxide-host`), Docker Engine, and SSH access for initial bootstrap/fallback.
- **Local development (from source):** Rust `1.99`+ (edition 2024), Node.js `>=22.18.0`, npm, and Docker/WSL2 if developing `crates/host_runner`.

Reproducible baseline benchmarks are planned in [Month 1 of the Roadmap](ROADMAP.md).

## Architecture Overview

```mermaid
flowchart LR
    B[Browser] -- "HTTP / WebSocket" --> P

    subgraph Panel["OpenOxide Panel (serve:all)"]
        P[Axum + Inertia UI]
        Q[Queue worker]
        S[Scheduler]
        R[Reverb]
        X{{ServerExecutor}}
        P --- X
        Q --- X
        S --- X
    end

    X -- "mTLS gRPC (direct)" --> H
    X -- "mTLS gRPC (dial-out tunnel :7443)" --> H
    X -. "SSH (russh) bootstrap / fallback" .-> H

    subgraph Server["Managed Server"]
        H["openoxide-host<br/>(systemd, static musl)"]
        T[Traefik proxy]
        D[Docker / Swarm]
        H --> D
        H --> T
        T --> D
    end
```

For detailed diagrams covering frontend/backend communication, remote agent transport, deployment flow, container/Swarm management, authentication, database interactions, backups/restore, and security trust boundaries, see **[ARCHITECTURE.md](ARCHITECTURE.md)**.

## Technology Stack

- **Backend:** Rust `1.99`+ (edition `2024`), [Laravel for Rust](https://laravel.com/rust/docs) `0.4`, Axum `0.8`, Tonic/Prost gRPC, Tokio, `russh` `0.45`, `wasmi` `2.0.5`
- **Database:** SQLite (only driver compiled into current builds; migrations are written portably for SQLite/Postgres)
- **Frontend:** Inertia v3, React 19, TypeScript 5.9, Tailwind CSS v4, `vite-plus`, `@xyflow/react`, CodeMirror, xterm.js
- **Host proxy & runtime:** Traefik, Docker Engine / Docker Swarm, `rclone` (backups)

## Security Overview

- Panel and `openoxide-host` authenticate with mutual TLS (panel-managed CA in `agent-ca/`) plus constant-time `{server_id}.{secret}` bearer tokens.
- `openoxide-host` enforces a shell-free exec allow-list of 17 programs (`docker`, `git`, `mkdir`, `test`, `tee`, `tar`, `unzip`, `rm`, `env`, `nixpacks`, `railpack`, `pack`, `rclone`, `openssl`, `install`, `dd`, `mv`) with subcommand/flag validation, path-prefix checks, symlink checks, and cleared environment variables.
- Sensitive model columns use `laravel::crypt::Encrypted<T>`; API tokens store SHA-256 hashes only; releases are verified with Ed25519 signatures against `deploy/release.pub`.
- Note: `openoxide-host` runs as root and the browser terminal defaults to enabled (`OPENOXIDE_AGENT_ALLOW_SHELL=true`); disable it when not required.
- For vulnerability reporting, see **[SECURITY.md](SECURITY.md)**. For the full code audit and hardening recommendations, see **[docs/security-audit.md](docs/security-audit.md)**.

## Comparison with Existing Alternatives

The table below lists **verifiable architectural facts** only. No speed, memory, or security superiority claims are made without reproducible benchmark evidence.

| Attribute | OpenOxide | Coolify | Dokploy | CapRover |
| --- | --- | --- | --- | --- |
| **License** | Apache-2.0 | Apache-2.0 | Apache-2.0 (core) | Apache-2.0 |
| **Primary backend language** | Rust | PHP (Laravel) | TypeScript / Node.js | TypeScript / Node.js |
| **Default database** | SQLite | PostgreSQL | PostgreSQL | File-based config / Docker |
| **Default reverse proxy** | Traefik | Traefik | Traefik | Nginx |
| **Remote execution model** | `openoxide-host` (mTLS gRPC + tunnel) with SSH fallback | SSH | SSH / Docker Swarm | Docker Swarm |
| **Project maturity** | Early-stage (`0.x`) | Mature open-source | Mature open-source | Mature open-source |

*Note: External project attributes reflect their publicly documented architectures and may evolve over time.*

## Development Roadmap

See **[ROADMAP.md](ROADMAP.md)** for the full six-month grant roadmap and proposed targets (explicitly separated from achieved results).

## Contributing

Contributions are welcome! Please read:

- **[CONTRIBUTING.md](CONTRIBUTING.md)** — Setup, coding standards, branch/commit conventions, and PR guidelines
- **[DEVELOPMENT.md](DEVELOPMENT.md)** — Local environment (`compose.dev.yml` or native)
- **[TESTING.md](TESTING.md)** — Running and writing tests
- **[CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)** — Community standards

## Community

- **GitHub Issues:** <https://github.com/ananddub/openoxide/issues>
- **GitHub Discussions:** <https://github.com/ananddub/openoxide/discussions> *(pending enablement by maintainer)*
- **Support Guide:** [SUPPORT.md](SUPPORT.md)
- **Chat (Zulip):** *Not yet active.* Will be linked here once confirmed and launched.

## Maintainer & Team

- **Anand Kumar Dubey** ([@ananddub](https://github.com/ananddub)) — Primary Maintainer
- **Badal Kumar** — Project Collaborator (growth, community, sponsorships, and partnerships)

See [MAINTAINERS.md](MAINTAINERS.md), [GOVERNANCE.md](GOVERNANCE.md), and [CONTRIBUTORS.md](CONTRIBUTORS.md).

## Sponsorship

[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-support-FFDD00?logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/openoxide)

If OpenOxide is useful to you, you can support it today on **[Buy Me a Coffee](https://buymeacoffee.com/openoxide)**.

OpenOxide has **no confirmed sponsors yet**. Proposed monthly sponsorship tiers, fund allocation plans, and GitHub Sponsors onboarding status are documented in **[FUNDING.md](FUNDING.md)** and **[SPONSORS.md](SPONSORS.md)**.

## License

Licensed under the **[Apache License 2.0](LICENSE.md)**. See [NOTICE](NOTICE) for attribution details.
