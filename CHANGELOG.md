# Changelog

All notable changes to OpenOxide are documented in this file.

This changelog is derived from Git tags and commit history on `master`, following [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Note:** OpenOxide is pre-1.0 (`0.x`). Releases before `v0.1.20` did not maintain this file; entries below summarize tagged milestones accurately from Git history.

## [Unreleased]

- Community, governance, architecture, CI/CD, security audit, and documentation site scaffolding.

## [v0.1.20] — 2026-12-19

### Added
- Workspaces (`workspaces`, members, invitations, active workspace switcher, photos, starring, scoped unique names).
- Swarm queue and realtime operations with cached Swarm snapshots.
- Typed Traefik configuration and enums.
- Swarm architecture UX improvements and Raft role auto-heal.
- Dev-only SQLite Studio (`/dev/db`, compiled in debug builds only).
- File-based logs (`move_logs_to_files` migration, `OPENOXIDE_LOG_DIR`).
- Swarm filters and SSH onboarding improvements.

## [v0.1.19] — 2026-12-17

### Fixed
- Allowed `https:` in CSP `form-action` and `img-src` so external redirects and remote icons work properly.

## [v0.1.18] — 2026-12-17

### Fixed
- Provisioned Swarm local host over SSH via `docker_gwbridge`.
- Sped up image builds with BuildKit cache mounts.

## [v0.1.17] — 2026-12-17

### Fixed
- Added timeouts for unreachable hosts and stalled transfers.
- Hardened Swarm deployment and backup handling.

## [v0.1.16] — 2026-12-17

### Added
- Swarm overview page.
- Apache License 2.0 (`LICENSE.md`) and updated branding.

## [v0.1.15] — 2026-12-17

### Documentation
- Updated `README.md` and added architecture right-click demo GIF (`docs/screenshots/architecture-rightclick-demo.gif`).

## [v0.1.14] — 2026-12-15

### Added / Changed
- Certificate, registry, and SSH key validation improvements; DNS notes and UI polish.
- Upgraded `laravel-rust` to `0.4.0`.
- Live deploy/metrics streaming, bulk service actions, topology canvas, and UI refresh.

## [v0.1.13] — 2026-12-14

### Changed
- Merged `laravel-rust-app` milestone updates.

## [v0.1.12] — 2026-12-14

### Changed
- Merged `laravel-rust-app` milestone updates.

## [v0.1.11] — 2026-12-14

### Fixed / Security
- Stopped publishing Traefik port `8080`.
- Hardened installer local-host setup.

## [v0.1.10] — 2026-12-13

### Documentation / UI
- Added `docs/screenshots/architecture.png` and hid incomplete DNS providers navigation item.

## [v0.1.9] — 2026-12-13

### Added
- Auto-pull missing toolbox image and publish `dubeyanand/openoxide-toolbox` in `scripts/release.sh`.

## [v0.1.8] — 2026-12-13

### Changed / Fixed
- Removed `.github/workflows/ci.yml` temporarily while shipping pending fixes across deployments, toolbox, and UI.

## [v0.1.7] — 2026-12-13

### Fixed
- Notification unread badge color and `destructive-foreground` token.

## [v0.1.6] — 2026-12-13

### Changed
- Removed Agent entry from the Servers context menu.

## [v0.1.5] — 2026-12-12

### Security
- Pinned the OpenOxide Ed25519 release signing public key in `deploy/release.pub`.

## [v0.1.4] — 2026-12-12

### Added
- Restaged host agent binaries on upgrade, per-container logs, and denser variables sheet.

## [v0.1.3] — 2026-12-12

### Changed
- Moved environment edit and delete actions into the environment picker.

## [v0.1.2] — 2026-12-12

### Added
- Database backups over pipes, agent-host tool support, SSH key and service editing, and UI polish.

## [v0.1.1] — 2026-12-11

### Added / Changed
- Separate deploy job queue and UI polish (tooltips, deployments, infra).

## [v0.1.0] — 2026-12-10

### Added
- Initial `scripts/release.sh`, `install.sh` (binary/docker modes), and prebuilt-image `compose.yml`.

[Unreleased]: https://github.com/ananddub/openoxide/compare/v0.1.20...HEAD
[v0.1.20]: https://github.com/ananddub/openoxide/releases/tag/v0.1.20
[v0.1.19]: https://github.com/ananddub/openoxide/releases/tag/v0.1.19
[v0.1.18]: https://github.com/ananddub/openoxide/releases/tag/v0.1.18
[v0.1.17]: https://github.com/ananddub/openoxide/releases/tag/v0.1.17
[v0.1.16]: https://github.com/ananddub/openoxide/releases/tag/v0.1.16
[v0.1.15]: https://github.com/ananddub/openoxide/releases/tag/v0.1.15
[v0.1.14]: https://github.com/ananddub/openoxide/releases/tag/v0.1.14
[v0.1.13]: https://github.com/ananddub/openoxide/releases/tag/v0.1.13
[v0.1.12]: https://github.com/ananddub/openoxide/releases/tag/v0.1.12
[v0.1.11]: https://github.com/ananddub/openoxide/releases/tag/v0.1.11
[v0.1.10]: https://github.com/ananddub/openoxide/releases/tag/v0.1.10
[v0.1.9]: https://github.com/ananddub/openoxide/releases/tag/v0.1.9
[v0.1.8]: https://github.com/ananddub/openoxide/releases/tag/v0.1.8
[v0.1.7]: https://github.com/ananddub/openoxide/releases/tag/v0.1.7
[v0.1.6]: https://github.com/ananddub/openoxide/releases/tag/v0.1.6
[v0.1.5]: https://github.com/ananddub/openoxide/releases/tag/v0.1.5
[v0.1.4]: https://github.com/ananddub/openoxide/releases/tag/v0.1.4
[v0.1.3]: https://github.com/ananddub/openoxide/releases/tag/v0.1.3
[v0.1.2]: https://github.com/ananddub/openoxide/releases/tag/v0.1.2
[v0.1.1]: https://github.com/ananddub/openoxide/releases/tag/v0.1.1
[v0.1.0]: https://github.com/ananddub/openoxide/releases/tag/v0.1.0
