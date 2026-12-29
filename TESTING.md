# Testing Guide

OpenOxide has **101** integration/feature test files in `tests/`, **87** unit test files under `src/*_test.rs`, **36** test files under `crates/*/tests/`, and **75** `*_test.rs` files under `crates/`.

## Running Tests

### Rust

```sh
# Full default workspace (Linux/WSL recommended because crates/host_runner is Unix-only)
cargo test --workspace

# Root panel crate only
cargo test

# Filter by test file or name
cargo test deployments
cargo test --test swarm

# Specific crate
cargo test -p oxos
cargo test -p builder
cargo test -p dns
cargo test -p agent_proto
```

### Frontend & Build Verification

```sh
npm run types:check    # TypeScript type checking (tsc --noEmit)
npm run check          # vite-plus lint and format check (vp check)
npm run check:fix      # auto-fix lint/format issues
npm run build          # production frontend asset build
```

### Rust Formatting & Linting

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

### Optional End-to-End Scripts

These scripts require a live Docker/Swarm environment and should **never** be run against production infrastructure:

- `scripts/e2e-swarm.sh` — Docker Swarm end-to-end verification
- `scripts/e2e-chaos.sh` — Chaos / failure-mode verification

## Test Organization Rules

1. **No inline test modules:** Never put `#[cfg(test)] mod tests { ... }` directly inside production source files.
   - Integration / HTTP feature tests go in `tests/<feature>.rs`.
   - Unit tests paired with a module go in a sibling `<module>_test.rs` file (wired via `#[cfg(test)] #[path = "<module>_test.rs"] mod tests;`).
2. **Use subsystem fakes** in HTTP feature tests (`queue::fake`, `mail::fake`, etc.) rather than hitting external services.
3. **Use `wiremock` / `tempfile` / `proptest` / `testcontainers`** (already listed in `[dev-dependencies]`) where appropriate.
4. **Never commit real secrets or certificates.** Test-only keys and fixtures belong in `tests/support/` (explicitly allowlisted in `.gitignore`).

## Writing Feature Tests

Follow existing patterns in `tests/` (see `tests/support/mod.rs` and e.g. `tests/services.rs`, `tests/swarm.rs`, `tests/workspace.rs`, `tests/webhooks.rs`):

- Test HTTP routes end-to-end with `app.get`, `app.post`, etc.
- Assert both happy paths and authorization / validation failures.
- Test jobs, listeners, and scheduled logic directly in dedicated test files.
- Do not write tests solely for framework internals.

## Known Test Environment Notes

- `crates/host_runner` requires Unix APIs; running `cargo test --workspace` natively on Windows will fail to compile `host_runner`. Use Linux, WSL2, Docker, or GitHub Actions (`ubuntu-latest`) for full-workspace verification.
- The current panel build compiles SQLite only (`features = ["database-sqlite", "s3", "reverb"]`).
