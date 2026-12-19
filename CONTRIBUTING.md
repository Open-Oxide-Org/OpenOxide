# Contributing to OpenOxide

Thank you for your interest in contributing to OpenOxide! Every contribution — bug reports, documentation, tests, reviews, and code — helps make the project better.

Please read our [Code of Conduct](CODE_OF_CONDUCT.md) before participating.

## First-Time Contributor Guide

1. Look for issues labeled `good first issue` or `help wanted` on [GitHub Issues](https://github.com/ananddub/openoxide/issues).
2. Comment on the issue before starting work so efforts are not duplicated.
3. Fork the repository and create a branch off `master`.
4. Make the smallest focused change that solves the problem, and add or update tests.
5. Run the relevant checks locally (see [Testing Commands](#testing-commands)).
6. Open a pull request against `master` using the PR template.

> **New to Rust or Laravel for Rust?** Check the existing sibling files in `src/http/handlers/`, `src/models/`, and `tests/`, and read [DEVELOPMENT.md](DEVELOPMENT.md) and [ARCHITECTURE.md](ARCHITECTURE.md).

## Required Dependencies

- **Rust** `1.99`+ (edition 2024; see [Cargo.toml](Cargo.toml)) with `rustfmt` and `clippy`
- **Node.js** `>=22.18.0` (or `>=24.11.0` / `>=26.0.0`; see [package.json](package.json)) and **npm**
- **Linux / WSL2 / Docker** recommended if working on `crates/host_runner` (uses Unix APIs such as `std::os::unix::process::CommandExt` and `libc::kill`)
- **Optional for building the host agent:**
  - `rustup target add x86_64-unknown-linux-musl wasm32-unknown-unknown`
  - A C compiler / `musl-tools`
- **Optional for containerized dev environment:** Docker and Docker Compose (`compose.dev.yml`)

## Local Development Setup

### Option A: Docker Dev Environment (recommended for cross-platform parity)

```sh
docker compose -f compose.dev.yml up
```

The panel runs with live reload (web server, queue worker, scheduler, and Vite) at `http://127.0.0.1:18000`, alongside local dev services (registry, MinIO, Vault, Mailpit). See [docker/dev/README.md](docker/dev/README.md) for details.

### Option B: Native Host Setup

```sh
git clone https://github.com/ananddub/openoxide.git
cd openoxide
cp .env.example .env
npm ci
```

Configure `.env` for local SQLite development (see [Environment Configuration](#environment-configuration)), then run migrations and start the dev stack:

```sh
cargo run -- migrate
npm run dev
```

For full details, see [DEVELOPMENT.md](DEVELOPMENT.md).

## Environment Configuration

Copy [.env.example](.env.example) to `.env`. **Important:** the current build compiles SQLite only (`features = ["database-sqlite", "s3", "reverb"]` in [Cargo.toml](Cargo.toml)), even though `.env.example` currently lists `postgres`. For local runs, set:

```dotenv
DB_CONNECTION=sqlite
DATABASE_URL=sqlite://storage/database.sqlite
```

Never commit `.env`, SQLite files, private keys, SSH credentials, or tokens.

## Build Commands

```sh
# Rust workspace build
cargo build

# Release panel binary
cargo build --release --locked

# Static openoxide-host agent + WASM monitor (Linux / musl target)
scripts/build-host.sh x86_64    # or aarch64

# Frontend production assets
npm run build
```

## Testing Commands

```sh
# Rust tests (full workspace on Linux; filter by name, e.g. cargo test deployments)
cargo test --workspace

# Formatting and linting (Rust)
cargo fmt --check
cargo clippy --all-targets

# Frontend checks
npm run types:check
npm run check
npm run build
```

See [TESTING.md](TESTING.md) for test organization, fakes, and subsystem test guidelines.

## Coding Standards

- **Backend (Rust):**
  - Format with `cargo fmt` (`max_width = 120` in `rustfmt.toml`) and keep `cargo clippy --all-targets` clean.
  - Keep handlers lean and resource-oriented (`index`, `show`, `create`, `store`, `edit`, `update`, `destroy`). Put non-CRUD operations in a focused sub-resource handler module.
  - Keep a model's factory and policy in the same file as the model.
  - **Database portability:** Use the Laravel for Rust schema builder, `#[model]` query builder, or portable ANSI SQL — avoid database-specific syntax.
  - **Typed builders:** Use typed builders in `crates/os` (`OsCli`, `sh!`/`ir!()`) and `crates/builder` instead of interpolated shell strings. If a needed builder method is missing, discuss adding it to the crate rather than using raw shell commands.
  - **Typed enums/structs:** Model static values (providers, roles, statuses, log levels, middleware types) as typed enums/structs rather than raw strings.
  - **Separate test files:** Never add inline `#[cfg(test)] mod tests { ... }` blocks inside production files. Place tests under `tests/` or dedicated `*_test.rs` files.
- **Frontend (TypeScript / React):**
  - TypeScript strict mode (`npm run types:check`).
  - Format and lint with `npm run check` (`vp check`, 4-space indent, single quotes, 120 print width; auto-fix with `npm run check:fix`).

## Branch Naming Conventions

Always branch from `master`:

- `feat/<short-description>` — new features
- `fix/<short-description>` — bug fixes
- `docs/<short-description>` — documentation changes
- `test/<short-description>` — test additions or improvements
- `refactor/<short-description>` — non-behavioral refactoring
- `chore/<short-description>` — tooling, dependencies, CI, or maintenance
- `security/<short-description>` — security fixes (coordinate privately first via [SECURITY.md](SECURITY.md)!)

## Commit Message Conventions

Use [Conventional Commits](https://www.conventionalcommits.org/) style, matching recent history:

```text
<type>(<optional scope>): <concise imperative summary>
```

Common types: `feat`, `fix`, `docs`, `test`, `refactor`, `style`, `chore`, `security`.

Example: `fix(webhooks): use constant-time comparison for GitLab token`

## Pull Request Guidelines

- Target the `master` branch.
- Keep PRs small and focused on one logical change.
- Fill out `.github/PULL_REQUEST_TEMPLATE.md` completely (description, related issue, testing completed, docs updates, security implications, breaking changes).
- Do not mix unrelated formatting changes with functional edits.
- Never commit secrets, real IP addresses, or unredacted logs.
- All required CI checks must pass before merge.

## Issue Reporting Process

- **Bugs:** Use the **Bug Report** template (`.github/ISSUE_TEMPLATE/bug_report.yml`) with version, OS, deployment mode, steps to reproduce, and sanitized logs.
- **Features:** Use the **Feature Request** template (`.github/ISSUE_TEMPLATE/feature_request.yml`).
- **Documentation:** Use the **Documentation** template (`.github/ISSUE_TEMPLATE/documentation.yml`).
- **Security issues:** **Never** open a public issue. Use [GitHub Private Vulnerability Reporting](https://github.com/ananddub/openoxide/security/advisories/new).

## Documentation Contribution Process

- Update root markdown docs (`README.md`, `ARCHITECTURE.md`, etc.) and matching pages in `docs-site/` when changing user-facing behavior, configuration, CLI commands, or APIs.
- Only document features that are implemented and verified in the repository.
- Test all documented commands before opening a PR.
- Verify the docs site builds cleanly (`cd docs-site && npm ci && npm run build`).

## Code Review Expectations

- Reviews are conducted by the primary maintainer (and scoped collaborators where appropriate) on a best-effort basis; OpenOxide does not promise fixed turnaround SLAs.
- Reviewers check correctness, security implications, adherence to typed-builder and database-portability conventions, test coverage, and scope.
- Expect constructive, specific feedback. Respond to review comments with follow-up commits or clear explanations.
- Maintainer approval is required before merging any pull request into `master`.
