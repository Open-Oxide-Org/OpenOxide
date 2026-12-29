# Release Process

This document describes how OpenOxide versions, builds, signs, publishes, upgrades, and rolls back releases.

## Maturity & Versioning Posture

OpenOxide uses [Semantic Versioning](https://semver.org/) and is currently in **pre-1.0 (`0.x`)** development.

- Tags follow `vMAJOR.MINOR.PATCH` (e.g., `v0.1.20`).
- Pre-release tags (e.g., `v0.2.0-rc.1`) are **never** announced to the in-app dashboard updater.
- Do **not** label OpenOxide "production-ready" or publish `v1.0.0` until supported by comprehensive integration/security testing and explicit primary maintainer approval.
- Note on current crate versions: `Cargo.toml` currently declares `version = "0.1.0"` and `crates/host_runner/Cargo.toml` declares `0.1.1`, while release tags advance via `OPENOXIDE_VERSION` passed at build time. Aligning crate versions with tags is tracked as a follow-up item.

## Release Branches & Tags

- Releases are tagged from reviewed commits on `master` only.
- Only the primary maintainer (`ananddub`) approves and publishes official releases.
- Tags are annotated or lightweight `vX.Y.Z` tags matching the `OPENOXIDE_VERSION` build argument.

## Release Artifacts

`scripts/release.sh <version-tag>` produces:

1. **Panel tarball:** `dist/openoxide-linux-<arch>.tar.gz`
   - Contains `openoxide-laravel`, `public/`, `resources/`, `database/`, `storage/app/agent/{x86_64,aarch64}/` (`openoxide-host` for both), `.env.example`, and `VERSION`.
   - Strips local `.env`, SQLite files, `.pem`/`.key`, SSH keys, `agent-ca/`, and `storage/app/private/`.
2. **SHA-256 checksum:** `dist/openoxide-linux-<arch>.tar.gz.sha256`
3. **Signed release manifest:** `dist/openoxide-release.jwt` (Ed25519-signed JWT verified against `deploy/release.pub`)
4. **Container images (Docker Hub):**
   - `dubeyanand/openoxide:<version>` and `:latest`

> **Architecture limitation:** `scripts/release.sh` builds the panel only for the host architecture it runs on (`openoxide-host` is built for both `x86_64` and `aarch64`) (published Docker Hub images are `x86_64`). Multi-architecture CI builds (`linux/amd64` + `linux/arm64`) are planned.

## Pre-Release Checklist

1. Confirm all changes are merged to `master` and CI checks pass (Rust fmt, clippy, tests; frontend types, check, build; security audit).
2. Update [CHANGELOG.md](CHANGELOG.md) with entries under the new version heading (moving items from `Unreleased`).
3. Verify release notes accuracy (features, fixes, breaking changes, upgrade notes, known limitations).
4. Verify no secrets or local artifacts are staged.
5. Obtain explicit primary maintainer approval.

## Building & Publishing (Current Local Procedure)

Prerequisites: Rust toolchain, Node/npm, `musl-tools` + targets (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `wasm32-unknown-unknown`), `zig` (cross-compiles the other architecture's `openoxide-host`), `gh auth login`, `docker login`, and the offline Ed25519 signing key matching [deploy/release.pub](deploy/release.pub).

```sh
# Full signed stable release (GitHub Release + Docker Hub)
OPENOXIDE_RELEASE_SIGNING_KEY=~/.config/openoxide/release.key \
OPENOXIDE_RELEASE_NOTES=notes.md \
./scripts/release.sh vX.Y.Z

# Optional flags:
#   --no-docker     GitHub Release only
#   --no-gh         Docker Hub only (still builds dist/ tarball + .sha256)
#   OPENOXIDE_RELEASE_MIN_VERSION=vA.B.C   Oldest version allowed to self-update directly
```

`scripts/release.sh` aborts before publishing if the signing key does not match `deploy/release.pub`.

### Key Rotation

To rotate the Ed25519 release signing key:
1. Replace `deploy/release.pub` with the new public key.
2. Publish one transition release signed with the **old** private key, setting `OPENOXIDE_UPDATE_PUBLIC_KEY=<old base64 body>`.
3. Sign all subsequent releases with the new private key.

## Verifying Release Checksums

```sh
sha256sum -c openoxide-linux-x86_64.tar.gz.sha256
```

The panel updater automatically verifies the Ed25519 signature of `openoxide-release.jwt`, downloads the artifact, validates its SHA-256 hash and size, and rejects tampered or pre-release manifests.

## Upgrade Instructions

- **Dashboard updater:** When a newer stable signed release is available, the sidebar displays an **Update** badge. The panel admin opens it, reviews the changelog, and starts the update. An external updater (systemd unit or Docker sidecar) verifies the release, backs up the database, migrates, checks `/up`, and updates connected agents.
- **Installer re-run:** Re-running `install.sh` upgrades in place while preserving `.env` and existing data (keeps existing install mode unless `--swarm` is explicitly passed).
- **Docker Compose:** `docker compose pull && docker compose up -d` (note: after a dashboard update that pins a local `openoxide-managed` image, re-run `install.sh --docker` to clear the pin).

## Rollback Instructions

- **Automatic rollback (dashboard updater):** If the new panel fails its `/up` health check, the updater automatically rolls back using the backed-up database and previous binary/image.
- **Host agent rollback:** Previous binaries are kept as `*.prev`. To roll back manually:
  ```sh
  laravel agent:rollback <server>
  ```
- **Manual panel rollback:** Restore the previous release tarball or Docker image tag (`dubeyanand/openoxide:vX.Y.Z`) and your pre-upgrade SQLite backup from `storage/app/updates/` or S3.

## Known Limitations

- SQLite is the only compiled database driver in current releases.
- Published panel container images are single-architecture (`x86_64`).
- The dashboard updater does not rewrite `compose.yml`.
- Updates cannot start while a deployment is actively running.
- Release builds currently run locally via `scripts/release.sh` without automated CI provenance or Sigstore/cosign signatures.
