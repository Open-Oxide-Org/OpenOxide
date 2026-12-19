# Development Guide

This guide covers setting up, running, and navigating the OpenOxide workspace locally.

## Prerequisites

| Tool | Version / Requirement | Notes |
| --- | --- | --- |
| Rust toolchain | `1.99`+ (edition `2024`) | Components: `rustfmt`, `clippy` |
| Node.js | `>=22.18.0` (or `>=24.11.0` / `>=26.0.0`) | Matches `engines` in `package.json` |
| npm | Comes with Node.js | Lockfile: `package-lock.json` |
| Docker + Compose | Optional | Recommended for `compose.dev.yml` and Linux parity |
| `musl-tools` + C compiler | Optional | Required for `scripts/build-host.sh` |
| `rustup` targets | Optional | `x86_64-unknown-linux-musl`, `wasm32-unknown-unknown` |

> **Windows note:** The panel (`openoxide-laravel`) and most frontend tooling work cross-platform, but `crates/host_runner` uses Unix APIs (`std::os::unix::process::CommandExt` and `libc::kill`). Use WSL2, Linux, or `compose.dev.yml` to build and test the full workspace.

## Workspace Layout

| Path | Purpose |
| --- | --- |
| `src/` | Panel application (`openoxide-laravel`, library crate `app`) |
| `src/app.rs` | Application bootstrap, migrations, ticks, routing, middleware |
| `src/routes/` | `web.rs`, `api.rs`, `channels.rs`, `projects.rs`, `infrastructure.rs`, `integrations.rs`, `settings.rs` |
| `src/http/handlers/` | Resource-oriented request handlers |
| `src/http/middleware/` | Security headers, CSP, Inertia props, Reverb/Vite/terminal proxies, update hold |
| `src/models/` | Database models, policies, and factories |
| `src/services/` | Core domain logic (`server_executor.rs`, `agent/`, `deploy/`, `update/`, `ssh.rs`, etc.) |
| `resources/js/` | Inertia v3 + React 19 + TypeScript + Tailwind v4 frontend |
| `database/migrations/` | 92 portable SQLite/Postgres schema migrations |
| `crates/host_runner` | `openoxide-host` static Linux agent |
| `crates/agent_grpc` | Tonic/Prost gRPC definitions & mTLS helpers (`proto/openoxide/agent/v1/agent.proto`) |
| `crates/wasm_monitor` | WASM guest monitor (`wit/openoxide-host.wit`; built separately for `wasm32-unknown-unknown`) |
| `crates/os` (`oxos`) | Typed OS, Docker, Git, rclone, archive, systemd, and SSH (`russh`) builders |
| `crates/builder` | Typed build and deploy plans |
| `crates/dns` | 7 DNS provider clients |
| `crates/platform` | Shared backup and mTLS helpers |
| `crates/sh_macros` | `sh!` / `ir!()` typed shell-script DSL macros |
| `tests/` | HTTP feature & integration tests |

## Option 1: Docker Development Stack

`compose.dev.yml` starts the panel with live reload plus local integration services:

```sh
docker compose -f compose.dev.yml up
```

Default ports (override via `.env` / environment):

| Service | Default URL |
| --- | --- |
| Panel (proxying Vite + Reverb) | `http://127.0.0.1:18000` |
| Reverb WebSocket | `127.0.0.1:18080` |
| Vite dev server | `127.0.0.1:15173` |
| Agent tunnel listener | `127.0.0.1:17443` |
| Local Docker registry | `127.0.0.1:15000` |
| MinIO S3 API / Console | `127.0.0.1:19000` / `19001` |
| HashiCorp Vault (dev mode) | `127.0.0.1:18200` |
| Mailpit SMTP / UI | `127.0.0.1:11025` / `18025` |

See [docker/dev/README.md](docker/dev/README.md) for local SSH provisioning (`scripts/provision-local-ssh.sh`) and troubleshooting.

## Option 2: Native Development

```sh
cp .env.example .env
# Update DB settings in .env for the compiled SQLite driver:
#   DB_CONNECTION=sqlite
#   DATABASE_URL=sqlite://storage/database.sqlite

npm ci
cargo run -- migrate
npm run dev
```

`npm run dev` runs four processes concurrently:
- `dev:server`: `cargo run -- migrate && cargo run` (restarted by `nodemon`)
- `dev:queue`: `cargo run --quiet -- queue:work --queue=deploys,default --concurrency=4`
- `dev:scheduler`: `cargo run --quiet -- schedule:work`
- `dev:vite`: `vp dev`

Useful commands:

```sh
cargo run -- route:list       # list registered routes
cargo run -- key:generate     # generate APP_KEY
cargo run -- list             # list console commands
```

In debug builds (`#[cfg(debug_assertions)]`), a SQLite inspector is mounted at `/dev/db`. It is not compiled into release builds.

## Building `openoxide-host` and `wasm_monitor`

```sh
rustup target add x86_64-unknown-linux-musl wasm32-unknown-unknown
scripts/build-host.sh x86_64     # or aarch64
```

Output is staged in `storage/app/agent/` (gitignored).

## Cargo Build Cache Note

`.cargo/config.toml` sets `build-dir = "{cargo-cache-home}/build/laravel-rust"`. In CI environments using `Swatinem/rust-cache`, override with `CARGO_BUILD_BUILD_DIR: '{workspace-root}/target'`.

## Code Conventions Summary

- Check sibling files before adding new code.
- Keep handlers resource-oriented and routes organized under `src/routes/`.
- Use `crates/os` and `crates/builder` typed builders — never hand-assembled shell strings.
- Place tests in `tests/` or separate `*_test.rs` files — never inline `#[cfg(test)]` in production files.
- Keep SQL portable across SQLite and Postgres via schema/query builders.
