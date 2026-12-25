# Common development commands. They wrap the npm scripts and cargo, which stay the source of truth.

# List the recipes.
default:
    @just --list

# List the recipes.
help: default

# Check the tools, create .env, install, compile and migrate.
setup:
    npm run setup

# Report setup problems without changing anything.
doctor:
    npm run doctor

# Run the panel, workers and Vite natively with live reload.
dev:
    npm run dev

# Run the Docker dev stack (panel on http://127.0.0.1:18000).
dev-docker:
    npm run dev:docker

# Stop the Docker dev stack; its volumes are kept.
dev-down:
    docker compose --env-file /dev/null -f compose.dev.yml down

# Build the frontend assets.
build:
    npm run build

# Typecheck and lint the frontend, then check all Rust targets.
check:
    npm run types:check
    npm run check
    cargo check --all-targets

# Run the Rust tests; arguments go to cargo test (e.g. `just test posts`).
test *args:
    cargo test {{ args }}

# Run the openoxide-host tests.
test-host:
    cargo test -p host_runner

# Check dependencies for security advisories (needs cargo-audit).
audit:
    cargo audit

# Format Rust and apply the frontend lint fixes.
fmt:
    cargo fmt
    npm run check:fix

# Show how to reclaim disk space; deletes nothing.
clean-hint:
    @echo "Native build output:  cargo clean"
    @echo "Frontend packages:    rm -rf node_modules"
    @echo "Docker dev data:      docker compose --env-file /dev/null -f compose.dev.yml down -v  (deletes the dev database)"
