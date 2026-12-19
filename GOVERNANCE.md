# Governance

OpenOxide currently uses a simple maintainer-led model, appropriate for a young project with one maintainer.

## Roles

- **Maintainer**: has write access, reviews and merges pull requests, triages issues and publishes releases. Listed in [MAINTAINERS.md](MAINTAINERS.md). The project owner is [@ananddub](https://github.com/ananddub).
- **Contributor**: anyone who opens an issue, pull request or review. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Decisions

Day-to-day decisions are made in issues and pull requests. The maintainer makes the final call, aiming for rough consensus and explaining the reasoning when declining a change. Larger changes should be proposed in an issue before implementation. Direction is tracked in the [ROADMAP](ROADMAP.md).

## Releases

Releases are built and published locally by a maintainer with `scripts/release.sh` and signed with the project's Ed25519 release key. There is no CI/CD release pipeline. See the README for details.

## Becoming a maintainer

Contributors with a sustained record of quality contributions and reviews may be invited by the existing maintainer(s) to become maintainers. This document will be updated when the maintainer group grows or if the project moves to an organization.

## Conduct and security

All spaces follow the [Code of Conduct](CODE_OF_CONDUCT.md). Vulnerabilities are handled under [SECURITY.md](SECURITY.md).

## License

OpenOxide is licensed under the [Apache License 2.0](LICENSE.md).
