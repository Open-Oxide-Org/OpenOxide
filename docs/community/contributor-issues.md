# Contributor Issue Drafts (18 Repository-Grounded Issues)

> **Status:** Drafts derived strictly from verified repository audit findings at `v0.1.20` (`bbbb182d`). Do **not** auto-publish to GitHub without maintainer review.

---

## 1. Update `.env.example` default database settings to SQLite
- **Labels:** `documentation`, `good first issue`, `backend`, `priority: high`
- **Difficulty:** Beginner
- **Problem description:** `.env.example` defaults to `DB_CONNECTION=postgres` and `DATABASE_URL=postgres://postgres@127.0.0.1/laravel`, while `Cargo.toml` compiles only `features = ["database-sqlite", "s3", "reverb"]`. New contributors copying `.env.example` hit immediate database connection failures.
- **Expected outcome:** `.env.example` defaults to SQLite (`DB_CONNECTION=sqlite`, `DATABASE_URL=sqlite://storage/database.sqlite`) with Postgres commented out as a portable future option.
- **Relevant files:** `.env.example`, `Cargo.toml`, `src/config/database.rs`
- **Implementation guidance:** Uncomment/set SQLite defaults and add a brief comment explaining Postgres requires enabling the driver feature in `Cargo.toml`.
- **Acceptance criteria:** Fresh copy of `.env.example` works with `cargo run -- migrate` without manual DB editing.
- **Testing requirements:** Follow `DEVELOPMENT.md` native setup on a clean database file and confirm migrations succeed.

## 2. Align `AGENTS.md` architecture notes with implemented `openoxide-host` agent
- **Labels:** `documentation`, `good first issue`, `agent`, `priority: medium`
- **Difficulty:** Beginner
- **Problem description:** `AGENTS.md` instructs contributors not to introduce standalone remote agents or gRPC layers, which contradicts the actual codebase (`crates/host_runner`, `crates/agent_grpc`, `crates/wasm_monitor`, `proto/openoxide/agent/v1/agent.proto`, and `src/services/server_executor.rs`).
- **Expected outcome:** `AGENTS.md` accurately describes the hybrid mTLS gRPC agent + SSH fallback architecture while keeping the typed-builder rule (`crates/os`, `crates/builder`).
- **Relevant files:** `AGENTS.md`, `ARCHITECTURE.md`
- **Implementation guidance:** Update the SSH-first bullet in `AGENTS.md` to reference `ServerExecutor`, `openoxide-host`, and `oxos` fallback.
- **Acceptance criteria:** Zero contradiction between `AGENTS.md`, `README.md`, and `ARCHITECTURE.md`.
- **Testing requirements:** Documentation review only; verify referenced file paths exist.

## 3. Add `license = "Apache-2.0"` metadata to remaining workspace sub-crates
- **Labels:** `chore`, `documentation`, `good first issue`, `priority: low`
- **Difficulty:** Beginner
- **Problem description:** Root `Cargo.toml`, `crates/os/Cargo.toml`, and `crates/sh_macros/Cargo.toml` specify `license = "Apache-2.0"`, while `agent_grpc`, `builder`, `dns`, `host_runner`, `platform`, and `wasm_monitor` omit the field.
- **Expected outcome:** Every workspace crate explicitly declares `license = "Apache-2.0"`.
- **Relevant files:** `crates/{agent_grpc,builder,dns,host_runner,platform,wasm_monitor}/Cargo.toml`
- **Implementation guidance:** Add `license = "Apache-2.0"` under `[package]` in each file (or use workspace inheritance).
- **Acceptance criteria:** `cargo metadata --no-deps` reports `Apache-2.0` for all 9 workspace packages.
- **Testing requirements:** Run `cargo metadata --no-deps` and `cargo check`.

## 4. Update panel HTML meta description in `src/app.rs`
- **Labels:** `documentation`, `frontend`, `good first issue`, `priority: low`
- **Difficulty:** Beginner
- **Problem description:** `src/app.rs` line 59 sets the default HTML meta description to `"OpenOxide is a self-hosted platform to deploy apps and databases over SSH."`, omitting Docker Swarm, Compose, and the `openoxide-host` agent.
- **Expected outcome:** Meta description reflects OpenOxide's actual tagline/purpose concisely.
- **Relevant files:** `src/app.rs`
- **Implementation guidance:** Update the string in `Head::new().description(...)`.
- **Acceptance criteria:** Rendered HTML `<meta name="description">` matches project positioning.
- **Testing requirements:** Run `cargo test welcome` (or add assertion checking the welcome HTML).

## 5. Use constant-time comparison for GitLab webhook token verification
- **Labels:** `security`, `backend`, `good first issue`, `priority: high`
- **Difficulty:** Beginner
- **Problem description:** `src/http/handlers/webhooks.rs` line 49 checks `Sha256::digest(token) == Sha256::digest(secret)` using standard equality rather than constant-time comparison (unlike `constant_time_eq` in `src/services/agent/mod.rs`).
- **Expected outcome:** Token digest verification uses constant-time byte comparison.
- **Relevant files:** `src/http/handlers/webhooks.rs`, `src/services/agent/mod.rs`
- **Implementation guidance:** Reuse a shared constant-time comparison helper on the SHA-256 digest slices.
- **Acceptance criteria:** Valid tokens still pass, invalid tokens fail, and no direct `==` compares secret digests.
- **Testing requirements:** Run `cargo test webhooks` and add a unit/feature case for mismatched tokens.

## 6. Review and scope unmatched webhook ping acknowledgement
- **Labels:** `security`, `backend`, `priority: medium`
- **Difficulty:** Intermediate
- **Problem description:** In `src/http/handlers/webhooks.rs` line 301, when no services match a webhook delivery, the handler checks `provider_secrets(delivery.kind, None)` across all users to acknowledge pings.
- **Expected outcome:** Document or tighten ping authentication so multi-workspace / multi-user panels avoid cross-user secret probing side effects.
- **Relevant files:** `src/http/handlers/webhooks.rs`, `tests/webhooks.rs`
- **Implementation guidance:** Evaluate per-provider or per-service webhook URLs or confirm single-tenant scope explicitly.
- **Acceptance criteria:** Clear design decision implemented with regression tests covering multi-user isolation.
- **Testing requirements:** Add multi-user webhook tests in `tests/webhooks.rs`.

## 7. Remove static default Reverb credentials from `compose.yml`
- **Labels:** `security`, `infrastructure`, `priority: high`
- **Difficulty:** Intermediate
- **Problem description:** `compose.yml` lines 26–27 fall back to static `openoxide-key` and `openoxide-secret` when `REVERB_APP_KEY` / `REVERB_APP_SECRET` are omitted from `.env`.
- **Expected outcome:** Production container generates and persists random Reverb credentials on first boot when unset (matching how `APP_KEY` is handled in `docker/prod/entrypoint.sh`).
- **Relevant files:** `compose.yml`, `docker/prod/entrypoint.sh`
- **Implementation guidance:** Persist generated `reverb-key` and `reverb-secret` under `storage/` if env vars and `*_FILE` secrets are empty, and remove hardcoded defaults from `compose.yml`.
- **Acceptance criteria:** Existing installs with `.env` keep their credentials; fresh `docker compose up` generates unique credentials persisted across restarts.
- **Testing requirements:** Test container startup with empty env vars, restart container, verify credentials remain stable and WebSocket connects.

## 8. Encrypt or prominently protect panel backups containing `app.key` and `agent-ca`
- **Labels:** `security`, `backend`, `priority: high`
- **Difficulty:** Advanced
- **Problem description:** `src/services/panel_backup.rs` writes `app.key` into `panel.tar.gz` and does not exclude `storage/app/agent-ca/`. Uploading this archive to an unencrypted S3 destination exposes both application encryption keys and the agent CA private key.
- **Expected outcome:** Panel backups support/default to client-side encryption (reusing `Destination.encryption_key` or a dedicated recovery passphrase) and warn operators before saving an unencrypted backup target.
- **Relevant files:** `src/services/panel_backup.rs`, `src/jobs/panel_backup.rs`, `src/http/handlers/panel_backups.rs`, `resources/js/pages/PanelBackup.tsx`, `src/config/agent.rs`
- **Implementation guidance:** Align panel backup archive encryption with `platform::utils::backup::database` patterns and add clear UI warnings when encryption is disabled.
- **Acceptance criteria:** Encrypted panel backup archive cannot be inspected without the key; restore flow decrypts cleanly; UI warns clearly if unencrypted.
- **Testing requirements:** Add round-trip snapshot/archive/encryption/restore tests in `tests/`.

## 9. Require explicit confirmation for SSH host key TOFU on new servers
- **Labels:** `security`, `backend`, `frontend`, `priority: medium`
- **Difficulty:** Intermediate
- **Problem description:** `src/services/ssh.rs` automatically captures and pins the server's SSH host key on first connection (`capture_host_key`) whenever `host_fingerprint` is unset, without letting the operator verify the SHA-256 fingerprint first.
- **Expected outcome:** Users can preview and explicitly accept the captured SSH host key fingerprint when adding or testing a new server.
- **Relevant files:** `src/services/ssh.rs`, `src/http/handlers/servers.rs`, `resources/js/pages/Servers.tsx`
- **Implementation guidance:** Return the captured fingerprint from `servers::test_raw` and display it for explicit confirmation before persisting on `Server.host_fingerprint`.
- **Acceptance criteria:** New SSH server additions surface the SHA-256 fingerprint; changed fingerprints on existing servers fail loudly.
- **Testing requirements:** Feature test verifying mismatched fingerprint rejection and new server capture flow.

## 10. Expose OpenOxide version on `/api/v1/version`
- **Labels:** `enhancement`, `backend`, `good first issue`, `priority: low`
- **Difficulty:** Beginner
- **Problem description:** `src/routes/api.rs` lines 45–47 return `{ "laravel": laravel::VERSION }` on both `/api/version` and `/api/v1/version`, omitting OpenOxide's own version.
- **Expected outcome:** `/api/v1/version` returns both `version` (from `services::update::current_version()`) and `laravel` (preserving backwards compatibility).
- **Relevant files:** `src/routes/api.rs`, `src/services/update/mod.rs`
- **Implementation guidance:** Keep the existing `laravel` field intact and add `"openoxide": current_version()`.
- **Acceptance criteria:** Existing callers still read `laravel`; new callers can read `openoxide`.
- **Testing requirements:** Add API feature test asserting both keys exist and match expected values.

## 11. Pin third-party GitHub Actions to reviewed commit SHAs
- **Labels:** `security`, `infrastructure`, `priority: medium`
- **Difficulty:** Beginner
- **Problem description:** Newly added workflows under `.github/workflows/` reference mutable major version tags (`@v7`, `@v6`, `@v3`, `@v2`, `@v4`, `@stable`).
- **Expected outcome:** Every third-party action is pinned to an immutable, reviewed 40-character commit SHA with the version tag in an inline comment.
- **Relevant files:** `.github/workflows/ci.yml`, `security.yml`, `docker.yml`, `docs.yml`, `release.yml`
- **Implementation guidance:** Resolve official tag SHAs via `gh api`, review upstream commits, pin SHAs, and rely on `.github/dependabot.yml` for ongoing updates.
- **Acceptance criteria:** All workflows pass on GitHub Actions with SHA pins.
- **Testing requirements:** Verify every workflow runs cleanly on a test PR.

## 12. Add multi-architecture (`linux/arm64` + `linux/amd64`) container build support
- **Labels:** `enhancement`, `infrastructure`, `help wanted`, `priority: medium`
- **Difficulty:** Advanced
- **Problem description:** `Dockerfile` and `scripts/release.sh` build single-architecture panel images (`x86_64` on Docker Hub). `install.sh` line 584 explicitly warns `aarch64` users about this limitation.
- **Expected outcome:** Documented and tested Buildx / cross-compile pipeline producing both `linux/amd64` and `linux/arm64` images and agent binaries.
- **Relevant files:** `Dockerfile`, `scripts/release.sh`, `scripts/build-host.sh`, `install.sh`
- **Implementation guidance:** Parameterize target triple in `Dockerfile` via `TARGETARCH` and test QEMU or native ARM64 builds without exceeding zero-budget CI limits.
- **Acceptance criteria:** Both `amd64` and `arm64` manifests resolve cleanly on test pulls; `install.sh` warning can be updated once verified.
- **Testing requirements:** Smoke-test container startup and `/up` healthcheck on both architectures.

## 13. Add CycloneDX/Syft SBOM generation to release artifacts
- **Labels:** `security`, `infrastructure`, `priority: medium`
- **Difficulty:** Intermediate
- **Problem description:** Releases publish `.tar.gz`, `.sha256`, and Ed25519 manifest JWT, but no Software Bill of Materials (SBOM) for Cargo/npm/Alpine dependencies.
- **Expected outcome:** Release workflow/script optionally generates and attaches a CycloneDX or SPDX JSON SBOM.
- **Relevant files:** `.github/workflows/release.yml`, `scripts/release.sh`, `RELEASE.md`
- **Implementation guidance:** Use free open-source tooling (`cargo-cyclonedx` or `syft`) with no paid accounts.
- **Acceptance criteria:** Valid SBOM JSON uploaded with release artifacts and verified with schema/parser.
- **Testing requirements:** Run SBOM generation on a dry-run `workflow_dispatch` build.

## 14. Evaluate upgrading pre-release `ssh-key` and `russh` dependencies in `crates/os`
- **Labels:** `security`, `backend`, `agent`, `priority: medium`
- **Difficulty:** Intermediate
- **Problem description:** `crates/os/Cargo.toml` pins `ssh-key = "0.7.0-rc.11"`, `russh = "0.45"`, and `russh-keys = "0.45"`.
- **Expected outcome:** Track security advisories and plan a clean upgrade to stable releases when compatible.
- **Relevant files:** `crates/os/Cargo.toml`, `src/services/ssh.rs`, `src/services/ssh_agent.rs`
- **Implementation guidance:** Review changelogs and run `cargo audit` first; upgrade in an isolated PR.
- **Acceptance criteria:** All SSH/agent tests pass with updated crates and zero new `cargo-audit` findings.
- **Testing requirements:** `cargo test -p oxos`, `cargo test ssh`, and live SSH probe test against a local test container.

## 15. Add configurable `CORS_ALLOWED_ORIGINS` for `/api/v1`
- **Labels:** `security`, `enhancement`, `backend`, `priority: low`
- **Difficulty:** Intermediate
- **Problem description:** `src/config/cors.rs` hardcodes `Allowed::Any` for origins, methods, and headers on `api/*` (`credentials: false`).
- **Expected outcome:** Operators can restrict API CORS origins via an optional env var without breaking default installs.
- **Relevant files:** `src/config/cors.rs`, `.env.example`, `docs-site/reference/environment-variables.md`
- **Implementation guidance:** Parse comma-separated origins from `OPENOXIDE_CORS_ORIGINS`; fall back to current default when unset.
- **Acceptance criteria:** Unset preserves existing behavior; configured origin restricts `Access-Control-Allow-Origin`.
- **Testing requirements:** Add HTTP feature test checking CORS preflight headers with and without the env var.

## 16. Align workspace crate versions with release tags
- **Labels:** `infrastructure`, `enhancement`, `priority: low`
- **Difficulty:** Beginner
- **Problem description:** `Cargo.toml` is at `0.1.0` and `crates/host_runner/Cargo.toml` is at `0.1.1`, while Git release tags are at `v0.1.20`.
- **Expected outcome:** Consistent versioning convention documented and enforced in `RELEASE.md` / `scripts/release.sh` (or workspace version inheritance).
- **Relevant files:** `Cargo.toml`, `crates/*/Cargo.toml`, `scripts/release.sh`, `RELEASE.md`
- **Implementation guidance:** Decide with the maintainer whether to bump crate versions per tag or continue stamping via `OPENOXIDE_VERSION`.
- **Acceptance criteria:** Documented single source of truth for version reporting across panel, agent, and tarballs.
- **Testing requirements:** Build panel + `openoxide-host` and verify reported versions match.

## 17. Publish reproducible baseline resource benchmarks
- **Labels:** `performance`, `documentation`, `testing`, `priority: medium`
- **Difficulty:** Intermediate
- **Problem description:** OpenOxide currently makes no benchmark claims because no reproducible measurement script or baseline report exists in the repository.
- **Expected outcome:** Reproducible benchmark script + published Month 1 baseline results (idle panel RAM/CPU, `openoxide-host` binary size and RSS, cold deploy timing) with exact hardware/OS/Docker versions.
- **Relevant files:** `docs-site/`, `scripts/` (new benchmark script), `README.md`
- **Implementation guidance:** Measure against clean Docker Compose/Swarm VM; commit raw commands, environment specs, and unmodified output.
- **Acceptance criteria:** Anyone can rerun the script and reproduce comparable measurements.
- **Testing requirements:** Execute 3 runs and report median + range.

## 18. Write 20 documented integration test scenarios covering core workflows
- **Labels:** `testing`, `documentation`, `help wanted`, `priority: high`
- **Difficulty:** Intermediate
- **Problem description:** While the repo has 101 `tests/*.rs` files, there is no curated checklist mapping end-to-end user scenarios (first register, server SSH bootstrap, agent connect, app deploy, rollback, Swarm scale, S3 backup/restore, workspace invite, API token auth, signed update) to automated tests.
- **Expected outcome:** Documented matrix of 20 integration scenarios identifying which are automated vs manual, closing high-value gaps (Month 2 / Month 4 roadmap).
- **Relevant files:** `TESTING.md`, `tests/`, `docs-site/`
- **Implementation guidance:** Audit existing `tests/*.rs` files first; map coverage; add missing high-signal tests.
- **Acceptance criteria:** 20 clear scenarios documented with exact `cargo test` commands and expected outcomes.
- **Testing requirements:** All referenced automated tests pass in CI (`ci.yml`).
