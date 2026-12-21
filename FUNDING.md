# Funding & Sponsorship

> **Status notice:** OpenOxide's sponsorship program and GitHub Sponsors profile are **proposed and pending eligibility, onboarding, and primary maintainer approval**. The only active funding channel is **[Buy Me a Coffee](https://buymeacoffee.com/openoxide)** (enabled in `.github/FUNDING.yml`), and all proposed tiers/benefits below require maintainer approval before publication.

## Proposed Initial Recipient

- **Proposed GitHub Sponsors recipient:** Anand Kumar Dubey (`@ananddub`, Primary Maintainer) — subject to GitHub Sponsors regional eligibility, onboarding, and verification.
- **Sponsorship & partnership coordination:** Badal Kumar (Project Collaborator; see [MAINTAINERS.md](MAINTAINERS.md)).

## Why OpenOxide Needs Sponsorship

OpenOxide is an Apache 2.0–licensed, self-hosted deployment platform built in Rust. Building, testing, securing, and documenting infrastructure software across Linux distributions, Docker Swarm, SSH, mTLS gRPC, and WebAssembly requires consistent engineering time and real test servers that cannot be sustained indefinitely out of pocket.

## How Sponsorship Funds Will Be Used

1. **Test & release infrastructure:** Linux VPS nodes (`x86_64` and `aarch64`) for testing deployments, Swarm clusters, agent upgrades, backups/restores, and reproducible benchmarks.
2. **CI/CD & automation:** Build capacity where free-tier runner quotas are insufficient for full Rust/musl/WASM/container builds.
3. **Security & maintenance:** Time for dependency audits, vulnerability remediation, code reviews, and security hardening.
4. **Documentation & community:** Maintaining technical guides, demo recordings, troubleshooting docs, and community knowledge-sharing sessions.

## Infrastructure Requirements

- 2–3 small Linux test VMs (Ubuntu/Debian, `x86_64` and `aarch64`) for single-host and multi-node Docker Swarm integration testing
- Object storage bucket (S3-compatible) for automated backup/restore verification
- Optional ARM64 build host or runner for multi-architecture container images

## Development Priorities

Funding prioritizes reliability, security, testing, documentation, and contributor onboarding — aligned with the six-month roadmap in [ROADMAP.md](ROADMAP.md). Sponsorship does **not** buy bypasses of code review, security standards, or governance ([GOVERNANCE.md](GOVERNANCE.md)).

## Financial Transparency

Once sponsorship or grant funding begins:
- Funds received and major infrastructure/development expenses will be summarized periodically in public updates (including the Month 6 grant utilization report).
- Personal banking/payment details and donor PII will never be published.
- Confirmed sponsors are listed in [SPONSORS.md](SPONSORS.md) only after explicit confirmation.

## Individual Sponsorship Opportunities

Individual developers and self-hosters who find OpenOxide useful can support ongoing maintenance today via **[Buy Me a Coffee](https://buymeacoffee.com/openoxide)**, and via GitHub Sponsors once onboarding is complete.

## Corporate Sponsorship Opportunities

Organizations using or evaluating OpenOxide can sponsor development, security audits, or specific roadmap milestones (while keeping all funded code Apache 2.0 open source).

## In-Kind Infrastructure Sponsorship

Cloud providers, bare-metal hosts, or developer-tool vendors can contribute in-kind resources such as:
- Test VPS / dedicated server credits (`x86_64` / `aarch64`)
- S3-compatible backup test storage
- CI build runners or security scanning tooling for open-source projects

## Proposed Monthly Sponsorship Tiers (Pending Maintainer Approval)

> All tier names, amounts, and benefits below are **draft proposals** and must be approved by the primary maintainer before publication on GitHub Sponsors.

| Tier | Monthly Amount | Proposed Benefits (Subject to Approval) |
| --- | --- | --- |
| **Community Supporter** | USD 5 | Name/handle acknowledgment in `SPONSORS.md` (opt-in) and supporter gratitude |
| **Individual Sponsor** | USD 25 | Above + priority recognition in monthly update acknowledgments (opt-in) |
| **Developer Sponsor** | USD 50 | Above + input on roadmap prioritization discussions |
| **Bronze Sponsor** | USD 100 | Above + small logo/name listing in `SPONSORS.md` |
| **Silver Sponsor** | USD 250 | Above + logo listing in `README.md` sponsors section |
| **Gold Sponsor** | USD 500 | Above + featured logo listing in `README.md` and documentation site |
| **Strategic Partner** | USD 1,000+ | Above + scheduled roadmap sync and public partner acknowledgment |

## Contact

To discuss corporate or in-kind sponsorship prior to GitHub Sponsors activation, contact the primary maintainer via GitHub (<https://github.com/ananddub>) or coordinate with Badal Kumar (see [MAINTAINERS.md](MAINTAINERS.md)).
