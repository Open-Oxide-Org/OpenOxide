# Getting Support

Thank you for using OpenOxide. Here is where to find help depending on your question.

> **Note:** OpenOxide is early-stage (`0.x`) open-source software maintained on a best-effort basis. No paid SLA or enterprise support tier currently exists.

## Documentation First

Before opening an issue, check the project documentation:

- [README.md](README.md) — Overview, verified features, and quick start
- [ARCHITECTURE.md](ARCHITECTURE.md) — System design, transports, and trust boundaries
- [DEVELOPMENT.md](DEVELOPMENT.md) — Local development setup
- [TESTING.md](TESTING.md) — Running and writing tests
- [RELEASE.md](RELEASE.md) — Upgrades, rollback, and release verification
- [docs-site/](docs-site/) — Documentation website source (not yet deployed to a public custom domain)

## Where to Ask

| Need | Channel |
| --- | --- |
| Usage questions, setup help, troubleshooting | [GitHub Discussions](https://github.com/ananddub/openoxide/discussions) (once enabled by maintainer) |
| Reproducible bugs | [GitHub Issues](https://github.com/ananddub/openoxide/issues/new/choose) (use the **Bug Report** form) |
| Feature requests & ideas | [GitHub Discussions](https://github.com/ananddub/openoxide/discussions) or **Feature Request** issue template |
| Documentation improvements | [GitHub Issues](https://github.com/ananddub/openoxide/issues/new/choose) (use the **Documentation** form) |
| Security vulnerabilities | [GitHub Security Advisories](https://github.com/ananddub/openoxide/security/advisories/new) (**never** public issues) |
| Community chat | *Not yet active.* A Zulip community URL will be added once confirmed and launched. |

## Writing a Helpful Support Request

Please include:

- OpenOxide version (shown in the sidebar or `VERSION` file)
- Installation mode (`swarm`, `docker`, or `binary`)
- Host OS, kernel, architecture (`x86_64` or `aarch64`), and Docker version
- Relevant **sanitized** logs (strip passwords, tokens, private keys, API keys, and private infrastructure IPs)
- Steps to reproduce the problem

## Scope

We gladly help with OpenOxide installation, configuration, deployments, `openoxide-host`, and bug triage. We cannot provide general Linux administration, third-party cloud provider billing support, or custom application debugging.
