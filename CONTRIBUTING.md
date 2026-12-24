# Contributing to OpenOxide

Thanks for helping. OpenOxide is a self-hosted PaaS written in Rust (Laravel for Rust, Axum, SQLite) with an Inertia + React + TypeScript + Tailwind frontend. See the [README](README.md) for the architecture.

Participation is governed by the [Code of Conduct](CODE_OF_CONDUCT.md). Report security problems privately, following [SECURITY.md](SECURITY.md), never in a public issue.

## Where to start

- Browse [`good first issue`](https://github.com/open-Oxide-Org/OpenOxide/labels/good%20first%20issue) and [`help wanted`](https://github.com/open-Oxide-Org/OpenOxide/labels/help%20wanted).
- For anything larger than a small fix, open an issue first so the approach can be agreed before you invest time. See the [ROADMAP](ROADMAP.md) for direction.

## Local setup

Follow [Run it locally](README.md#run-it-locally) in the README: `npm run setup && npm run dev` natively, or `npm run dev:docker` for the dev container. Docker is also needed to exercise deployments.

Requirements: Rust 1.99 or newer (edition 2024), Node.js (`^22.18.0 || ^24.11.0 || >=26.0.0`, matching `package.json`) with npm, and Docker (for the dev container and for exercising deployments).

```sh
git clone https://github.com/open-Oxide-Org/OpenOxide.git && cd OpenOxide
docker compose --env-file /dev/null -f compose.dev.yml up -d --build --wait --wait-timeout 900
```

The dev panel listens on `http://127.0.0.1:18000` and keeps `node_modules/`, `target/` and `storage/` in Docker volumes (see [docker/dev/README.md](docker/dev/README.md) for ports, logs and local SSH setup). Passing `--env-file /dev/null` prevents a local `.env` from leaking into the dev container. Run `npm install` on the host only if you want to run frontend checks or Vite outside Docker.

The `laravel` CLI runs app commands (`laravel route:list`, `laravel migrate`). If it is not installed, use `cargo run -- <command>`. Building the static `openoxide-host` agent is described in the README under "Development & Building `openoxide-host`".

## Checks before opening a PR

Rust:

```sh
cargo fmt --check
cargo check --all-targets
RUST_MIN_STACK=16777216 cargo test --workspace
cargo clippy --all-targets
```

Frontend:

```sh
npm run types:check
npm run check          # npm run check:fix to auto-fix
npm run build
```

## Conventions

The full list lives in [AGENTS.md](AGENTS.md). The ones reviewers enforce most:

- **Match existing patterns.** Look at sibling files first. Keep handlers lean and resource-oriented (`index`, `show`, `create`, `store`, `edit`, `update`, `destroy`).
- **Typed builders, not shell strings.** Operations on remote servers, Docker, Git, systemd, files and builds go through `crates/os` and `crates/builder`. Do not add raw `sh -c` or string-interpolated commands. If a builder method is missing, add it to the crate or open an issue.
- **Typed values.** Model static values (schemes, roles, statuses, providers, log levels) as enums or structs, not string literals.
- **Database portability.** Use the schema builder, the `#[model]` query builder or portable ANSI SQL. No SQLite-only or Postgres-only syntax. Migrations are forward-only.
- **Separate test files.** Never put inline test functions inside production files. Put tests under `tests/` or in dedicated `*_test.rs` files (loaded via `#[cfg(test)] #[path = "..._test.rs"] mod tests;`). Test app behavior with HTTP feature tests and subsystem fakes, not framework behavior.
- **Comments** only for a non-obvious reason, never to narrate code.
- **Releases are local.** There is no CI/CD release pipeline and PRs must not add one. Maintainers publish with `scripts/release.sh`.

## Pull requests

- Keep a PR to one logical change, branched from `master`.
- Describe what changed and why. Include screenshots for UI changes.
- Add or update tests, and run the checks above. Say so in the PR if something could not be run.
- Update the README or `CHANGELOG.md` when behavior visible to users changes.
- Do not commit secrets, `.env` files, or release keys.

By contributing you agree that your contributions are licensed under the [Apache License 2.0](LICENSE.md).
