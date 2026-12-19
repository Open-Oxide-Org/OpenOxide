# Grant Application Supporting Document (Draft)

> **Status:** Internal supporting draft only. **Not submitted.** Do not submit any grant application without explicit maintainer approval.

## Project Summary

- **Name:** OpenOxide
- **Repository:** <https://github.com/ananddub/openoxide>
- **License:** Apache License 2.0
- **Tagline:** A lightweight, Rust-powered, open-source self-hosted deployment platform.
- **Current version:** `v0.1.20` (pre-1.0 / `0.x`, active development)
- **Primary maintainer:** Anand Kumar Dubey (`@ananddub`)
- **Project collaborator (growth, community, sponsorships, partnerships):** Badal Kumar

## Problem & Technical Differentiators (Verified Facts)

Self-hosting teams want a transparent, open-source deployment panel they control end-to-end. OpenOxide implements:
- A single-process Rust control panel (`serve:all`) built on Laravel for Rust 0.4, Axum, SQLite, and Inertia + React 19.
- A static Linux host agent (`openoxide-host`, `musl`) with mTLS gRPC (direct + NAT-friendly outbound tunnel `:7443`), WASM guest monitoring (`wasmi`), and a strict 17-binary shell-free exec allow-list, with SSH (`oxos` + `russh`) bootstrap and fallback.
- Typed OS, Docker, Git, and build-plan builders (`crates/os`, `crates/builder`, `sh_macros`) instead of interpolated shell strings.
- Verified support for Docker Swarm & Compose, 6 builders, 6 database types, 7 DNS providers, 12 notification channels, S3 encrypted service backups, multi-workspace RBAC, Traefik `/infra` editing, and Ed25519-signed release manifests.
- Existing automated test base: 101 `tests/*.rs`, 87 `src/*_test.rs`, 36 `crates/*/tests/`, and 75 `crates/*_test.rs` files.

*(No unverified speed, memory, or security superiority claims are made; baseline benchmarks are explicitly scheduled in Month 1.)*

## Six-Month Work Plan Summary

See [ROADMAP.md](../../ROADMAP.md) for the complete Month 1–6 checklist:
1. **Month 1:** Reproducible dev env, install docs, roadmap, 3-min demo, baseline benchmarks.
2. **Month 2:** Integration testing, deployment reliability, error handling, troubleshooting docs.
3. **Month 3:** Auth/RBAC review, secrets improvements, agent security review, dependency review, community session #1.
4. **Month 4:** Multi-server/Swarm improvements, backup & restore testing, operational reliability.
5. **Month 5:** Technical tutorials, contributor onboarding, `good first issue` triage, structured feedback.
6. **Month 6:** Documented release, security & reliability report, grant utilization report, community session #2.

## Proposed Targets vs Actual Current Values

| Metric | 6-Month Target | Actual Today |
| --- | --- | --- |
| Cumulative installations | 100 | Not yet measured |
| Monthly active users | 30 | Not yet measured |
| External contributors | 10 | See `CONTRIBUTORS.md` |
| Documented integration test scenarios | 20 | Pending (`docs/community/contributor-issues.md` #18) |
| Technical guides | 10 | Docs site scaffolded (`docs-site/`) |
| Community sessions | 2 | 0 |
| Documented project release | 1 | 0 post-grant milestone releases |

## Open Prerequisites Before Submission

- Confirm exact budget, milestone disbursements, and recipient legal/banking details directly with the primary maintainer (never stored in this repo).
- Record the 3-minute technical demo video against verified running features.
- Publish initial baseline benchmarks if required by the grant reviewers.
- Obtain explicit approval from Anand Kumar Dubey before submitting.
