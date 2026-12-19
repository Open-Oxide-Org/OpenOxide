# Roadmap

This is a direction, not a commitment: there are no dates, and priorities follow what users report. Open an issue to propose or discuss an item. Shipped changes are listed in the [CHANGELOG](CHANGELOG.md).

## Today

Applications (6 source types, 6 builders), Compose and Swarm stacks, six databases, templates, DNS (7 providers), Traefik and certificates, secrets and vaults, S3 backups, schedules, a live topology canvas, notifications (12 channels), a bearer-token API, an audit log, signed self-updates, and an mTLS gRPC host agent with SSH fallback. See the README for the full list.

## Themes

- **Stability and hardening.** Fewer rough edges in Swarm provisioning, agent upgrades and rollbacks, timeouts for unreachable hosts, and installer reliability.
- **Security.** Continued review of the agent channel, secret handling and the update path.
- **Database support.** The panel is SQLite-only today. Broader driver support is a possibility, not a plan.
- **Platform reach.** Release builds are currently single-architecture for the panel image. Wider architecture coverage is desirable.
- **API and automation.** Grow the `/api/v1` surface beyond deployments and schedules.
- **Docs and onboarding.** More guides, screenshots and examples.
- **Community.** Labelled starter issues, clearer contribution paths, GitHub Discussions and a public project board when the maintainer enables them.

## Not planned

A hosted SaaS offering, and CI/CD-driven release pipelines (releases stay local and signed).
