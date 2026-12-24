# Developer Guide

For full local setup instructions, see [DEVELOPMENT.md](https://github.com/Open-Oxide-Org/openoxide/blob/master/DEVELOPMENT.md) and [TESTING.md](https://github.com/Open-Oxide-Org/openoxide/blob/master/TESTING.md).

## Quick Local Commands

```sh
# Docker live-reload environment (panel on http://127.0.0.1:18000)
docker compose -f compose.dev.yml up

# Native dev (set DB_CONNECTION=sqlite and DATABASE_URL=sqlite://storage/database.sqlite in .env)
npm ci
cargo run -- migrate
npm run dev

# Verification checks
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run types:check
npm run check
npm run build
```

## Key Conventions

- Resource-oriented handlers under `src/http/handlers/`
- Typed builders in `crates/os` and `crates/builder` (no ad-hoc interpolated shell strings)
- Portable SQL via Laravel for Rust schema and `#[model]` query builders
- Separate test files (`tests/` and `*_test.rs`) — no inline `#[cfg(test)]` blocks in production files
- Windows note: `crates/host_runner` requires Unix APIs; use WSL2, Linux, or `compose.dev.yml` for full-workspace builds/tests
