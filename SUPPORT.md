# Getting Support

- **Read the docs first.** The [README](README.md) and [documentation site](https://docs.openoxide.in) cover installation, configuration variables, updates and architecture. [CONTRIBUTING.md](CONTRIBUTING.md) and [docker/dev/README.md](docker/dev/README.md) cover building and running from source.
- **Questions and bugs.** Search [existing issues](https://github.com/open-Oxide-Org/OpenOxide/issues), then open a new one using the bug report or feature request template. Include your OpenOxide version, install mode (Swarm, Compose or binary) and relevant logs (redact secrets and tokens first):
  - **Docker Swarm (default):** `docker service logs openoxide-panel_panel`
  - **Docker Compose:** `docker compose logs`
  - **Binary (systemd):** `journalctl -u openoxide`
- **Security issues.** Do not file them publicly. Follow [SECURITY.md](SECURITY.md).
- **Conduct concerns.** See [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

GitHub Discussions is not enabled for this repository yet, so Issues is the single support channel. OpenOxide is maintained by volunteers, so there is no guaranteed response time or SLA.
