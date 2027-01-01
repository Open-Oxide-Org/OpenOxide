<div align="center">

<img src="docs/assets/openoxide-logo.svg" alt="OpenOxide logo" width="88">

# OpenOxide

**Your own deployment platform, on your own servers.**

Push code, run databases and manage every server from one panel.<br>
Open source, written in Rust, and light enough to share a small VPS with your apps.

[![Release](https://img.shields.io/github/v/release/Open-Oxide-Org/OpenOxide?color=10b981)](https://github.com/Open-Oxide-Org/OpenOxide/releases)
[![License](https://img.shields.io/badge/license-Apache--2.0-10b981)](LICENSE.md)
[![Rust](https://img.shields.io/badge/Rust-1.99-10b981?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Discord](https://img.shields.io/badge/chat-Discord-10b981?logo=discord&logoColor=white)](https://discord.gg/33h8jPuuS)

[Website](https://www.openoxide.in) · [Docs](https://docs.openoxide.in) · [Releases](https://github.com/Open-Oxide-Org/OpenOxide/releases) · [Issues](https://github.com/Open-Oxide-Org/OpenOxide/issues) · [Discord](https://discord.gg/33h8jPuuS)

<img src="docs/screenshots/canvas.png" alt="An OpenOxide project canvas with running databases, an app and a Compose stack, and a link between two libSQL databases" width="100%">

</div>

## What is OpenOxide?

OpenOxide is a self-hosted deployment panel. Install it on a Linux server, connect a Git repo, and it builds your app, runs it in Docker, and puts it on your domain with HTTPS.

The same panel runs your databases, Docker Compose stacks and Docker Swarm clusters. Start with one server and add more when you need them.

> OpenOxide is pre-1.0 and moving fast. Check the [changelog](CHANGELOG.md) before you upgrade.

## Quick start

On a Linux server:

```sh
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash
```

This installs Docker if it is missing and starts the panel on Docker Swarm. Open the URL it prints (port `8000` by default) and register. **The first account becomes the admin**, so do this right away.

To add remote servers, also allow UDP `7443` to the panel so their agents can connect directly. Open TCP `80` and `443` for app domains.

Then:

1. **Check your server.** The machine you installed on is added for you. Add others under **Servers**.
2. **Create a project** and add an app, a database, a Compose stack or a template.
3. **Deploy**, then add a domain.

<details>
<summary><b>Other ways to install</b></summary>

```sh
# Plain Docker Compose
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash -s -- --docker

# Release binary with systemd, no container for the panel
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash -s -- --binary

# A different port
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | PORT=9000 bash
```

Prebuilt releases are `x86_64` only for now. See the [installation guide](https://docs.openoxide.in/installation) for every option.

</details>

To upgrade, click **Update** in the sidebar or run the installer again. Your data and settings are kept.

### Uninstall

```sh
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/uninstall.sh | bash -s -- --yes
```

Removes the panel and the server agent from this machine. Your apps, databases, their volumes and Traefik keep running, and the panel's data is kept. Add `--purge-data` to delete that data too, `--agent-only` to remove just the agent, or use `--dry-run` instead of `--yes` to preview.

## Features

### Apps and deployments

- **Sources:** GitHub, GitLab, Gitea, Bitbucket, any Git URL, a Docker image or an uploaded archive.
- **Builds:** Dockerfile, Nixpacks, Railpack, Heroku or Paketo buildpacks, or a static site.
- **Deploys:** push to deploy, live build logs, cancel, and roll back to an earlier deployment.
- **Patch files:** change, add or delete files on top of your Git checkout before the build, without committing to the repository.
- **Compose and templates:** run your own Compose files, or pick from a catalog of 500+ templates.
- **Projects:** group services by environment, share variables, and view them as a canvas, grid or list.

### Databases

- **Engines:** PostgreSQL, MySQL, MariaDB, MongoDB, Redis and libSQL. Drag a line between two libSQL databases to make one a replica of the other.
- **Backups:** scheduled database and volume backups to S3-compatible storage, with restore from the panel. The panel can back itself up too.
- **Database Studio:** browse and edit data, run queries, inspect table structure and explore relations in a diagram.
- **Schema explorer:** tables, views, indexes, functions and triggers in one resizable tree. Right-click to view a definition or generate SQL, or select several tables to diagram only those.

![Database Studio with the schema explorer open beside a diagram of PostgreSQL tables and their relations](docs/screenshots/database-studio.png)

### Servers

- **Firewall:** manage ufw or firewalld rules, with a guard against locking yourself out of SSH.
- **Packages:** update, install and remove system packages, reboot, and see past runs.
- **Monitoring:** live CPU, memory, disk and network charts, plus metrics for each container.
- **Terminal and logs:** open a shell on a server or in a container from your browser.
- **Files and Docker:** browse files on servers, in containers and in S3 buckets, and inspect what Docker has on each server.
- **Fail2Ban:** manage it and see banned addresses from the server page.
- **Cleanup:** clear unused Docker data by hand or automatically.
- **Host tools:** server setup installs Git, rclone, Nixpacks, Railpack, `pack` and the other tools it needs straight onto the host.

![Server firewall page listing firewalld rules, ports and what each one is for](docs/screenshots/firewall.png)

#### Servers behind NAT are fine

Each server runs a small agent, `openoxide-host`, that connects **out** to your panel over [iroh](https://www.iroh.computer) (encrypted QUIC). The panel and each agent have their own Ed25519 key and only accept the peer they were paired with. The agent needs no open inbound port, so a home lab or a private network works too. When a direct UDP connection is not possible, traffic goes through a relay.

The agent is one static binary. It checks the SHA-256 of every update and goes back to the previous version if the new one cannot reach the panel. If the agent is offline, OpenOxide falls back to SSH, which is also used to set up servers.

| Panel setting | What it does |
| --- | --- |
| `OPENOXIDE_IROH_BIND` | `ip:port` of the UDP socket agents dial (the installer uses `0.0.0.0:7443`; for Docker installs, change the port with `TUNNEL_PORT`). The link is off when empty. |
| `OPENOXIDE_IROH_PUBLIC` | `host:port` agents are told to dial, if it differs from the panel's public host and listen port. |
| `OPENOXIDE_IROH_RELAY` | `default` (n0's public relays), `disabled` or your own `https://` relay. |

The panel's private key lives in `storage/app/private/agent-identity`. Back it up: if you lose it, every server has to be paired again.

### Docker Swarm

- **Clusters:** create one, join servers as managers or workers, and see every node on a map.
- **Services:** scale, set placement rules, roll back, and see which node runs each task.
- **Worker deploys:** pick a worker as the target and the manager places the service there.
- **Safer maintenance:** preview what draining a node will do before you do it, and get an alert if the cluster loses quorum.

### Domains, HTTPS and DNS

- **Routing:** Traefik is managed for you on each server, with redirects, basic auth and an editor for its config files.
- **Certificates:** automatic TLS, your own certificates, or self-signed ones.
- **DNS:** edit records at Cloudflare, Route 53, Hostinger, OVH, Porkbun, Infomaniak and Spaceship. Domain fields suggest names from your zones.
- **Analytics:** requests, latency, status codes, top paths and a map of visitor countries.

### Secrets

Reference secrets instead of pasting them in. OpenOxide connects to HashiCorp Vault, Doppler, Infisical, AWS Secrets Manager, AWS Parameter Store, Azure Key Vault, Scaleway and Phase. Test a connection, list its key names, and pick one straight from the variables editor.

### Automation and AI

- **Schedules:** cron jobs in a service, on a server or on the panel, with run history.
- **Workflows:** chain commands, deploys, backups, HTTP requests, conditions and notifications in a visual editor. Start them by hand, on a schedule, or from a webhook, a Git push or an event such as a failed backup.
- **MCP server:** 25 tools that let Claude Code and other AI clients check status, read logs, deploy, roll back, restart or stop services. Each token only gets the scopes you pick.
- **REST API:** trigger and follow deployments and schedules with an API token.

### Teams and alerts

- **Workspaces:** invite people as admins or members. Removing someone also signs them out.
- **Audit log:** see who changed what, and export it.
- **Notifications:** Slack, Discord, Telegram, Lark, Mattermost, email (SMTP or Resend), ntfy, Gotify, Pushover, SMS and custom webhooks.

![Overview page with server CPU, memory and network charts, running services, recent deployments and one failed service flagged](docs/screenshots/overview.png)

## Benchmarks & Footprint

![Panel RAM](https://img.shields.io/badge/panel_RAM-~50–55_MB-10b981)
![Agent RAM](https://img.shields.io/badge/agent_RAM-7.5–10_MiB-10b981)
![External database](https://img.shields.io/badge/external_DB_or_cache-none-10b981)

Measured at idle on our own installs:

| Component | RAM | CPU | On disk |
| --- | --- | --- | --- |
| **Panel** (release build, SQLite) | ~50–55 MB typical, ~22 MiB on a fresh install¹ | ~0.2% | 1.4 MB database² |
| **Server agent** (`openoxide-host`) | 7.5–10 MiB³ | 0.2% | ~13 MB static binary |
| **Proxy** (`openoxide-traefik`) | ~32 MiB | ~0.03% | – |
| **External database or cache** | **None needed** | – | – |

The panel is one Rust binary with the web server, job queue, scheduler and realtime updates built in, and its data lives in SQLite. There is no separate Postgres or Redis to run.

**Leave headroom for builds:** `docker build` can use far more memory and CPU than this while it runs, but that is your app being built, not OpenOxide.

Check it on your own server:

```sh
docker stats --no-stream            # panel and proxy
systemctl status openoxide-host     # server agent
```

<sub>¹ Empty `v0.1.23` container in `docker stats`; the process itself shows 30 MB RSS. ² `database.sqlite` on an active test panel; it grows with use. ³ Process RSS, measured before the agent moved to iroh. `systemctl` can show much more (40.6M in one test) because it also counts page cache.</sub>

## Command line

### On the panel host

The installer adds an `openoxide-panel` command that works with every install type:

```sh
openoxide-panel status                                 # panel version and health
openoxide-panel version                                # installed release
openoxide-panel logs -f                                # follow the panel logs
openoxide-panel server:list                            # servers and their agents
openoxide-panel user:list                              # accounts
openoxide-panel reset-password you@example.com         # locked out? set a new password
```

Run `openoxide-panel list` to see every command. The old `openoxide` name keeps working for now, with a deprecation note.

### From anywhere

`openoxide` is the remote CLI (`crates/cli`). It talks to the panel's `/api/v1` with an API token from Settings → API tokens:

```sh
cargo install --path crates/cli
openoxide login --url https://panel.example.com        # asks for the token
openoxide deploy my-project/production/web --wait
openoxide logs my-project/production/web -f
```

In CI set `OPENOXIDE_URL` and `OPENOXIDE_TOKEN`. `--json` prints only JSON on stdout. Exit codes: `0` success, `1` API error, `2` usage, `3` auth or scope, `4` not found, `5` conflict, `6` deployment failed, `7` timeout.

<a id="run-it-locally"></a>

## Development

You need Linux, Rust 1.99+, Node.js 22.18+ (or 24.11+) and a C compiler.

```sh
git clone https://github.com/Open-Oxide-Org/openoxide.git && cd openoxide
just setup && just dev
```

No [`just`](https://github.com/casey/just)? Use `npm run setup && npm run dev`. On macOS, or to keep everything in Docker, use `npm run dev:docker`.

The Docker stack serves the panel on `http://127.0.0.1:18000` and listens for agents on UDP `17443`.

```sh
RUST_MIN_STACK=16777216 cargo test --workspace   # tests
npm run types:check && npm run check             # frontend checks
```

| Path | What is there |
| --- | --- |
| `src/`, `resources/js/` | The panel: Laravel for Rust backend, Inertia + React + TypeScript + Tailwind frontend |
| `crates/host_runner` | The `openoxide-host` agent (`scripts/build-host.sh` builds the static musl binary) |
| `crates/agent_proto` | Panel to agent protocol over iroh |
| `crates/os`, `crates/builder` | Typed OS, Docker, Git and SSH builders, and build and deploy plans |
| `crates/platform`, `crates/dns` | Server setup and backup helpers, DNS provider clients |
| `crates/cli` | The `openoxide` remote CLI |
| `crates/push_relay`, `crates/workflow`, `crates/wasm_monitor`, `crates/sh_macros` | Push notification relay, workflow graphs and runner, WASM monitor, shell-script macros |

More in [DEVELOPMENT.md](DEVELOPMENT.md) and [TESTING.md](TESTING.md). For how it works inside, see [ARCHITECTURE.md](ARCHITECTURE.md). For how releases are built and signed, see [RELEASE.md](RELEASE.md).

## Contributing

Bug reports, ideas and pull requests are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and the [roadmap](ROADMAP.md).

Found a security problem? Please [report it privately](https://github.com/Open-Oxide-Org/OpenOxide/security/advisories/new), not in a public issue. See [SECURITY.md](SECURITY.md).

## Support

Need help? Read the [docs](https://docs.openoxide.in), ask on [Discord](https://discord.gg/33h8jPuuS) or [open an issue](https://github.com/Open-Oxide-Org/OpenOxide/issues).

If OpenOxide is useful to you, star the repo or [buy us a coffee](https://buymeacoffee.com/openoxide).

## Infrastructure sponsor

<a href="https://voxihost.pl/">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/sponsors/voxihost-logo-white.svg">
    <img src="docs/assets/sponsors/voxihost-logo-dark.svg" alt="VoxiHost" width="180">
  </picture>
</a>

[VoxiHost](https://voxihost.pl/) sponsors OpenOxide with VPS infrastructure for testing.

## License

[Apache License 2.0](LICENSE.md)
