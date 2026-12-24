# Security Audit & Supply-Chain Report

> **Audit scope:** Static review of the OpenOxide repository at `v0.1.20` (`bbbb182d`). No runtime penetration test or dynamic fuzzing was performed, and no production code was silently modified.

## Review Coverage

Reviewed: authentication, authorization/RBAC, session management, secrets handling, remote agent authentication & exec allow-list, API access controls, input/webhook validation, container permissions, command execution, network communication, database access, dependency hygiene, logging of sensitive information, and backup security.

## Strengths Verified

- **mTLS + bearer token on agent links:** Panel runs a private CA (`agent-ca/`), verifies client certificates belong to the authenticated server (`peer_matches`), and compares `{server_id}.{secret}` in constant time (`src/services/agent/mod.rs`).
- **Shell-free exec allow-list:** `crates/host_runner/src/capabilities/exec.rs` restricts execution to 17 binaries, validates subcommands/flags, enforces absolute path prefixes and symlink checks, clears the environment (`env_clear()`), denies `LD_`/`GIT_`/`DOCKER_`/`PATH`/`HOME`/`SHELL`/`BASH_ENV`/`ENV`/`IFS`, and kills process groups on timeout/cancel.
- **Encrypted secrets at rest:** 17 model columns use `laravel::crypt::Encrypted<T>` with `#[serde(skip)]` / `#[serde(skip_serializing)]`; API tokens store SHA-256 hashes only (`src/models/api_token.rs`).
- **S3 service backup encryption & redaction:** `Destination` supports `encryption_enabled`, `encryption_key`, and `redact()` for logs/output.
- **Signed release manifests:** Ed25519 JWT verification against `deploy/release.pub` (`src/services/update/release.rs`).
- **Browser terminal protections:** `Origin == Host` check plus per-user ticket verification (`src/http/middleware/terminal_proxy.rs`).
- **HTTP security headers & rate limits:** CSP, `X-Content-Type-Options: nosniff`, `Cache-Control: no-store, private`, HTTPS-only HSTS & Inertia history encryption, and rate limiting on login (`5/min`), webhooks (`120/min`), deploys, setup, backups, and connection tests.
- **Debug-only SQLite Studio:** `/dev/db` is gated behind `#[cfg(debug_assertions)]`.
- **Small `unsafe` surface:** Limited to `libc::madvise` (`serve_all.rs`), PTY syscalls (`host_runner/src/pty.rs`), WASM FFI (`wasm_monitor/src/guest.rs`), and `build.rs`.

---

## Findings: Priority Fixes vs Optional Hardening

### High / Priority Fixes (Recommended Separate PRs)

| ID | Area | Finding | Evidence | Recommended Fix |
| --- | --- | --- | --- | --- |
| **SEC-1** | Backup security | Panel backups write `app.key` into `panel.tar.gz` and do **not** exclude `agent-ca/` (despite the warning in `src/config/agent.rs`). Sending a panel backup to an unencrypted S3 bucket exposes both encryption and CA private keys. | `src/services/panel_backup.rs`, `src/config/agent.rs` | Require or strongly default client-side archive encryption for panel backups, and clearly warn in the UI/docs when backing up unencrypted. |
| **SEC-2** | Webhooks | GitLab token verification compares `Sha256::digest(token) == Sha256::digest(secret)` without constant-time comparison; unmatched pings accept any user's provider secret (`provider_secrets(delivery.kind, None)`). | `src/http/handlers/webhooks.rs` (lines 49, 301) | Reuse constant-time byte comparison (`constant_time_eq`) and evaluate scoping ping acknowledgement. |
| **SEC-3** | Container defaults | `compose.yml` falls back to static defaults `REVERB_APP_KEY=openoxide-key` and `REVERB_APP_SECRET=openoxide-secret` when omitted from `.env`. | `compose.yml` (lines 26–27) | Generate random values in `docker/prod/entrypoint.sh` when unset (just like `APP_KEY`) or require non-empty secrets. |
| **SEC-4** | SSH host verification | When `server.host_fingerprint` is absent, `capture_host_key` performs Trust-On-First-Use (TOFU) without explicit user confirmation of the fingerprint. | `src/services/ssh.rs` | Surface the captured SHA-256 fingerprint in the UI for operator confirmation before saving/bootstrapping. |

### Medium / Supply-Chain & CI Improvements

| ID | Area | Finding | Recommended Fix |
| --- | --- | --- | --- |
| **SUP-1** | Dependencies | `crates/os/Cargo.toml` uses pre-release `ssh-key = "0.7.0-rc.11"` and `russh = "0.45"` / `russh-keys = "0.45"`. | Track upstream stable releases; review via `cargo-audit` and Dependabot (`.github/dependabot.yml`). |
| **SUP-2** | CI/CD | No active GitHub Actions workflows existed on `master` (previous `ci.yml` was removed in `v0.1.8`). | Merge `.github/workflows/{ci,security,docker,docs,release}.yml` and enable required checks. |
| **SUP-3** | Action SHA pinning | Workflow files currently use major version tags to avoid fabricated SHAs. | Pin third-party actions to reviewed commit SHAs before enforcing branch protection. |
| **SUP-4** | SBOM & signed artifacts | `scripts/release.sh` signs the manifest with Ed25519 locally, without SBOM generation or CI provenance/cosign attestations. | Add CycloneDX/Syft SBOM generation to release workflow and document verification. |

### Low / Optional Hardening & Documentation Drift

| ID | Area | Finding | Recommended Action |
| --- | --- | --- | --- |
| **OPT-1** | Host header | `src/app.rs` uses `middleware.trust_hosts(["*"])` (intentional for IP/LAN access), contradicting old `README.md`. | README updated; consider optional strict host allowlist env var for domain-fronted installs. |
| **OPT-2** | CORS | `src/config/cors.rs` allows any origin/method/header on `api/*` (`credentials: false`). | Document or add configurable `CORS_ALLOWED_ORIGINS`. |
| **OPT-3** | CSP | `script-src` and `style-src` include `'unsafe-inline'` (required for Inertia/Vite inline bootstrap). | Evaluate nonce-based CSP if supported by upstream `laravel-rust` / Inertia middleware. |
| **OPT-4** | Root agent & shell | `openoxide-host` runs as root and `OPENOXIDE_AGENT_ALLOW_SHELL` defaults to `true`. | Document clearly; consider defaulting shell access to opt-in for hardened installs (breaking change — requires maintainer approval). |
| **OPT-5** | `.env.example` | Defaults to `DB_CONNECTION=postgres` while `Cargo.toml` compiles SQLite only. | Update `.env.example` to SQLite in a focused PR. |
| **OPT-6** | API version | `/api/v1/version` returns `laravel::VERSION` instead of OpenOxide's version. | Return OpenOxide version alongside framework version without breaking existing clients. |
| **OPT-7** | Crate license metadata | 6 sub-crates omit `license = "Apache-2.0"` in their `Cargo.toml`. | Add `license = "Apache-2.0"` across workspace crates. |

---

## Manual GitHub Security Configuration Checklist

- [ ] Enable **GitHub Private Vulnerability Reporting** (`Settings → Security → Code security and analysis`).
- [ ] Enable **Dependabot alerts** and **Dependabot security updates**.
- [ ] Enable **Secret scanning** and **Push protection** (free for public GitHub repositories).
- [ ] Configure a **branch protection rule / ruleset** on `master`:
  - Require pull request before merging (at least 1 approving review from maintainer/CODEOWNERS).
  - Require status checks (`Rust (fmt, clippy, test)`, `Frontend (types, check, build)`, `Build documentation site`).
  - Block force pushes and branch deletions.
- [ ] Pin third-party GitHub Actions to reviewed commit SHAs.
- [ ] Verify offline backup of the Ed25519 release signing private key matching `deploy/release.pub`.
- [ ] Keep `OPENOXIDE_RELEASE_SIGNING_KEY` and Docker Hub credentials out of fork PRs.
