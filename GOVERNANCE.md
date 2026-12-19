# Governance

This document describes how OpenOxide is owned, maintained, and governed as an open-source project under the [Apache License 2.0](LICENSE.md).

## Project Ownership

- **Repository:** <https://github.com/ananddub/openoxide>
- **Primary Maintainer & Project Lead:** Anand Kumar Dubey (`ananddub`)
- **License:** Apache License 2.0 (preserving original copyright notices and Git attribution; see [LICENSE.md](LICENSE.md) and [NOTICE](NOTICE)).

Any change to repository ownership, licensing, or governance structure requires explicit approval from the primary maintainer.

## Roles and Responsibilities

### Primary Maintainer

- Sets technical direction and architectural principles
- Reviews and approves pull requests, releases, and security advisories
- Manages repository settings, branch protections, release signing keys, and publishing infrastructure
- Approves sponsorship tiers, benefits, and public funding disclosures before publication
- Ensures compliance with the [Code of Conduct](CODE_OF_CONDUCT.md) and [Security Policy](SECURITY.md)

### Project Collaborators

Collaborators hold scoped responsibilities delegated by the primary maintainer. Currently listed collaborators and their exact scopes are documented in [MAINTAINERS.md](MAINTAINERS.md).

- Collaborators may triage issues, coordinate community feedback, prepare documentation, manage outreach/partnerships within their stated scope, and review pull requests in their areas.
- Collaborators do **not** publish releases, rotate signing keys, transfer repository ownership, or make binding financial/legal commitments without primary maintainer approval.

### Contributors

Anyone who submits issues, documentation, translations, reviews, bug fixes, or feature pull requests is a contributor. Contributors are expected to:

- Follow [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md)
- Keep changes focused, tested, and aligned with repository conventions
- Avoid exposing credentials or sensitive infrastructure information

## Technical Decision-Making Process

1. **Small changes** (bug fixes, docs, localized refactors): Decided directly in the pull request review by the primary maintainer.
2. **Significant changes** (new dependencies, architecture changes, transport/security model changes, breaking database or API changes): Open a GitHub Issue or Discussion outlining the motivation, design, alternatives, and migration impact before submitting a large PR.
3. **Final call:** When consensus cannot be reached through discussion, the primary maintainer makes the final technical decision and documents the rationale in the issue or PR.

## Community Decision-Making Process

Community-facing decisions (discussion categories, contributor onboarding, documentation structure, events, outreach, and partnerships) are coordinated between the primary maintainer and the collaborator responsible for growth and community, with public input gathered in GitHub Discussions or Issues where appropriate.

## Maintainer Nomination Process

Contributors who demonstrate sustained, constructive involvement (e.g., high-quality PRs, reliable issue triage, helpful reviews, and adherence to the Code of Conduct) may be nominated to become a collaborator or maintainer by an existing maintainer:

1. Private discussion among existing maintainers confirming scope and willingness.
2. Written agreement on responsibilities and expectations.
3. Update to [MAINTAINERS.md](MAINTAINERS.md) via pull request, approved by the primary maintainer.

## Conflict Resolution Process

1. **Direct conversation:** Participants are encouraged to resolve technical disagreements respectfully in the relevant issue or PR.
2. **Maintainer mediation:** If discussion stalls or becomes unproductive, the primary maintainer facilitates resolution.
3. **Code of Conduct concerns:** Reported privately under [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) and handled confidentially.

## Release Approval Process

- Releases are built and signed only with explicit approval from the primary maintainer.
- Stable tags (`vX.Y.Z`) require passing checks, updated release notes/changelog, SHA-256 checksums, and an Ed25519-signed release manifest matching `deploy/release.pub`.
- Pre-1.0 (`0.x`) releases are not labeled "production-ready" without sufficient testing and maintainer sign-off.
- See [RELEASE.md](RELEASE.md) for the full procedure.

## Sponsorship Transparency

- All sponsorship accounts, tiers, and benefits must be **verified, active, and approved by the primary maintainer** before publication.
- No organization is listed in [SPONSORS.md](SPONSORS.md) until its sponsorship is confirmed.
- Sponsorship does not buy privileged code merge rights or override technical/security review standards.
- Funding utilization and grant reporting will be documented publicly as funds are received (see [FUNDING.md](FUNDING.md)).

## Changes to Governance

Changes to this document are proposed via pull request and require approval from the primary maintainer.
