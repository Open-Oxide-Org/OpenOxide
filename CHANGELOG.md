# Changelog

Notable changes per release. Dates are tag dates (UTC). Release assets and notes are on the [Releases page](https://github.com/open-Oxide-Org/OpenOxide/releases). Entries are summarized from the tagged commit messages. Versions follow `v0.x.y` while the project is pre-1.0.

## [Unreleased]

## [0.2.0-beta.3] - 2026-12-31

### Added

- A Stable/Beta update channel toggle in the dashboard's update sheet, for panel admins. Beta also offers pre-releases, and switching back never downgrades.
- Pre-release tags are now published with a signed manifest, so panels on the Beta channel can verify and offer them.

### Changed

- `OPENOXIDE_UPDATE_FEED` is now unset by default. Setting a custom URL replaces the channel chosen in the dashboard.

## [0.2.0-beta.2] - 2026-12-31

### Upgrading from v0.1.24

- The panel and `openoxide-host` now talk over `iroh` (UDP), not gRPC (TCP). Agents from v0.1.24 and earlier cannot dial the new panel: it reinstalls them over SSH during the update. A server with no SSH key has to be enrolled again with a new join token.
- Open UDP 7443 (or `TUNNEL_PORT`) on the panel. A dashboard update keeps the old Compose file, which publishes TCP only, so hosts go through the `iroh` relay until you re-run `install.sh`.
- `OPENOXIDE_TUNNEL_LISTEN` is still read when `OPENOXIDE_IROH_BIND` is unset.
- After an agent is upgraded, the panel installs any missing host tool and reports the ones it could not install.
- A deployment on a connected host now runs its source checkout, image build, Compose and Swarm steps and proxy changes as tasks on that host. Older agents and SSH servers are deployed to as before.
- A host whose agent supports it now keeps the logs of new deployments, server setups, schedule runs, backups and cleanups in `/var/log/openoxide`; the panel reads them from there, and they cannot be read while the host is away. Older agents and SSH servers keep their logs on the panel as before.
- Hosts join through the standalone `agent-install.sh`, which the panel's join command now uses; `install.sh --agent` still works and runs it. It only connects the host: Docker, the host tools and Traefik are installed by the server's Setup in the panel, which runs over SSH.

- This release adds a database migration for two-factor authentication.
- Notification URLs that point at loopback or a cloud metadata address are now refused, and their redirects are no longer followed.
- Host-side security fixes reach a server only once its agent is updated.

### Added

- Two-factor authentication: authenticator app (TOTP) codes with one box per digit, single-use recovery codes, and a password confirmation before changing the settings.
- A developer inspector at `/dev/inspector` for traces, queues, agents and pub/sub. It exists only in debug builds with the `devtools` feature, so release binaries do not include it.

### Security

- Creating, changing, running and deleting a server or panel script schedule takes someone who manages the server's workspace. Members could do this before.

- Running host commands and changing the Swarm or its join tokens now takes someone who manages the server's workspace.
- Notification requests are limited to `http` and `https`, pinned to the checked address, and failed response bodies are not returned. Private networks stay reachable unless `OUTBOUND_BLOCK_PRIVATE_NETWORKS=true`.
- The agent's exec, file and upload paths are resolved through symlinks before they are checked, and its identity files cannot be overwritten.
- Collected command output is capped at 64 MiB.
- A repeated webhook delivery from a provider that signs its body no longer deploys or starts a workflow a second time.
- A Compose deployment logs a warning when it asks for host access, such as privileged mode or the Docker socket. It is not blocked.

### Changed

- Deployments, removals, route changes and WireGuard setup on a current agent are sent to the host as whole tasks instead of many separate commands.
- Run history, setup history, service logs and the host journal are no longer re-read on a timer: the panel says when there is more. A service's logs and a server's journal are followed on the host while the page is visible.
- The panel now runs on Laravel for Rust 0.7. Sign-in attempts are limited to five per minute for each email and client network (an IPv6 `/64` counts as one), and every attempt counts until one succeeds. The forgot-password limit groups IPv6 the same way.

### Fixed

- A panel restart or lost link no longer leaves a deployment task running on the host to interfere with the next deployment.
- `serve:all` runs the panel's periodic updates whichever of its processes started them.
- An agent update goes over SSH when the agent's link is relayed or the upload drops it, and is refused while the host is running commands.
- Late relay replies are no longer reported as failed agent handshakes.

### Removed

- The `openoxide-toolbox` container and image. `openoxide-host` runs every command directly on the host, and server Setup over SSH and the panel after an agent update install any missing tool there. Setup, agent updates and `uninstall.sh` remove an existing `openoxide-toolbox` container; `docker rm -f openoxide-toolbox` does it by hand.

## [v0.1.24] - 2026-12-26

- feat: choose a Swarm target for a service; new services default to Swarm on servers that are in a cluster
- feat: stack deploys, node pinning, task locations, and backups and file access on the node that runs the task
- feat: Swarm workload view, drain previews, cluster cleanup, moving servers between clusters, and alerts
- feat: Database Studio object tree with context menu, and a new workspace header and ERD diagram
- fix: Database Studio lag; MySQL 8 permissions in `openoxide-host`
- fix: the Swarm node sheet applies availability, role and label changes only on Save
- docs: new README with screenshots and benchmarks
- upgrade: runs one migration (Swarm target on services); update connected agents to get the new Swarm and Database Studio permissions

## [v0.1.23] - 2026-12-25

- fix: the Analytics world map stayed empty; the panel now downloads DB-IP's free country database (`OPENOXIDE_GEOIP_DOWNLOAD`, `OPENOXIDE_GEOIP_DB`)
- fix: the map colors every country instead of the top 10, and says why when it is empty

## [v0.1.22] - 2026-12-25

- feat: server firewall controls (firewalld and ufw, with guards against locking yourself out)
- feat: server package updates, installs, removals and reboot, with run history
- feat: DNS name type-ahead on domain fields, and colored record-type dots
- feat: Vault `Test & list keys` and `Pick from Vault` with provider icons
- feat: project canvas auto-layout
- fix: vault provider `config_json` is no longer exposed
- fix: `pg_stat_statements` database insights
- fix: double-submitted deletes no longer 404; removed workspace members are signed out
- fix: `/swarm` Refresh and `/projects` scrollbar; remove the sidebar `Help & support` link

## [v0.1.21] - 2026-12-25

- feat: outbound agent tunnel, MCP server, host_runner hardening and DX polish

## [v0.1.20] - 2026-12-19

- feat: workspaces, swarm queue/realtime operations, snapshots cache, typed Traefik config

## [v0.1.19] - 2026-12-17

- fix: allow https form-action and img-src in CSP so external redirects and remote icons work

## [v0.1.18] - 2026-12-17

- fix: provision swarm local host over SSH via docker_gwbridge, speed up image builds with BuildKit cache

## [v0.1.17] - 2026-12-17

- fix: add timeouts for unreachable hosts and stalled transfers, harden swarm deploy and backups

## [v0.1.16] - 2026-12-17

- feat: Swarm overview page, Apache-2.0 license and new branding

## [v0.1.15] - 2026-12-16

- docs: update README and add architecture right-click demo GIF

## [v0.1.14] - 2026-12-15

- Merge of the `laravel-rust-app` branch for v0.1.14

## [v0.1.13] - 2026-12-14

- Merge of the `laravel-rust-app` branch for v0.1.13

## [v0.1.12] - 2026-12-14

- Merge of the `laravel-rust-app` branch for v0.1.12

## [v0.1.11] - 2026-12-14

- Stop publishing Traefik port 8080; harden installer local-host setup

## [v0.1.10] - 2026-12-13

- docs: add architecture screenshot and hide DNS providers nav item

## [v0.1.9] - 2026-12-13

- Auto-pull missing toolbox image and publish toolbox in release script

## [v0.1.8] - 2026-12-13

- chore: remove GitHub CI/CD workflows and ship pending fixes

## [v0.1.7] - 2026-12-12

- Fix notification unread badge color and destructive-foreground token

## [v0.1.6] - 2026-12-12

- Remove Agent from the Servers context menu

## [v0.1.5] - 2026-12-12

- Pin the OpenOxide release signing public key

## [v0.1.4] - 2026-12-12

- Restage host binaries on upgrade, per-container logs, denser variables sheet

## [v0.1.3] - 2026-12-12

- Move environment edit and delete actions into the environment picker

## [v0.1.2] - 2026-12-12

- Database backups over pipes, agent-host tool support, SSH key and service editing, UI polish

## [v0.1.1] - 2026-12-11

- UI polish (tooltips, deployments, infra) and separate deploy job queue

## [v0.1.0] - 2026-12-10

- Add release script, curl installer (binary/docker modes), and prebuilt-image compose

[v0.1.20]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.19...v0.1.20
[v0.1.19]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.18...v0.1.19
[v0.1.18]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.17...v0.1.18
[v0.1.17]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.16...v0.1.17
[v0.1.16]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.15...v0.1.16
[v0.1.15]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.14...v0.1.15
[v0.1.14]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.13...v0.1.14
[v0.1.13]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.12...v0.1.13
[v0.1.12]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.11...v0.1.12
[v0.1.11]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.10...v0.1.11
[v0.1.10]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.9...v0.1.10
[v0.1.9]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.8...v0.1.9
[v0.1.8]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.7...v0.1.8
[v0.1.7]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.6...v0.1.7
[v0.1.6]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.5...v0.1.6
[v0.1.5]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.4...v0.1.5
[v0.1.4]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.3...v0.1.4
[v0.1.3]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.2...v0.1.3
[v0.1.2]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.1...v0.1.2
[v0.1.1]: https://github.com/open-Oxide-Org/OpenOxide/compare/v0.1.0...v0.1.1
[v0.1.0]: https://github.com/open-Oxide-Org/OpenOxide/releases/tag/v0.1.0

