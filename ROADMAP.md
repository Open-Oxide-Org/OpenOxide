# OpenOxide Roadmap

This roadmap outlines our **planned** six-month open-source milestone plan (proposed for grant support) and distinguishes clearly between **current verified status** and **future targets**.

> **Status disclaimer:** Items below are plans and targets — **not** achieved metrics or guaranteed delivery dates. Timelines depend on maintainer availability and funding.

## Current Baseline (Verified at `v0.1.20`)

- Single-process Rust panel (`serve:all`) on Laravel for Rust 0.4 + Axum + SQLite + Inertia/React 19.
- Static Linux agent (`openoxide-host`) with mTLS gRPC (direct + outbound tunnel `:7443`), WASM monitor, exec allow-list, and SSH fallback (`oxos` + `russh`).
- Docker Swarm overview, multi-user workspaces, Traefik `/infra` editor, topology canvas, S3 backups, 7 DNS providers, 12 notification channels, `/api/v1` bearer tokens, and Ed25519-signed release updates.
- Automated test base: 101 `tests/*.rs` files, 87 `src/*_test.rs` files, and 111 crate test files.
- Open gaps addressed by this plan: CI/CD reactivation, multi-arch releases, documentation website, security hardening, and contributor onboarding.

---

## Six-Month Grant Roadmap

### Month 1 — Foundation & Reproducibility
- [ ] Reproducible development environment (verified Docker + native SQLite setup)
- [ ] Installation documentation covering Swarm, Compose, and binary/systemd modes
- [ ] Public roadmap and contributor onboarding docs
- [ ] Three-minute technical demo recording (verified features only)
- [ ] Reproducible baseline benchmarks (methodology, hardware, commands, raw results published — no unverified claims)

### Month 2 — Reliability & Testing
- [ ] Automated CI/CD integration testing (Rust, frontend, container, docs builds)
- [ ] Deployment reliability improvements (timeouts, retries, failure diagnostics)
- [ ] Consistent error handling and user-facing recovery guidance
- [ ] Troubleshooting documentation grounded in real failure modes

### Month 3 — Security & Community
- [ ] Authentication and authorization review (including workspace RBAC and API tokens)
- [ ] Secrets management improvements (panel backup encryption / `agent-ca` separation, Compose default secrets, `.env.example`)
- [ ] Remote agent (`openoxide-host`) security review (mTLS, exec allow-list, shell-toggle guidance, SSH TOFU mitigation)
- [ ] Dependency and supply-chain review (`cargo-audit`, Dependabot, `ssh-key` / `russh` upgrades, SBOM)
- [ ] Community knowledge-sharing session #1

### Month 4 — Operations & Multi-Server Resilience
- [ ] Multi-server and Docker Swarm management improvements
- [ ] End-to-end backup and restoration testing (including S3 encrypted backups and panel disaster recovery)
- [ ] Operational reliability checks (agent upgrades/rollback, log rotation, retention pruning)

### Month 5 — Adoption & Contributor Experience
- [ ] Technical tutorials (first app deploy, Compose/Swarm stacks, S3 backups, DNS, agent troubleshooting)
- [ ] Streamlined contributor onboarding & `good first issue` triage
- [ ] Structured user feedback collection via GitHub Discussions and Issues

### Month 6 — Release, Transparency & Wrap-Up
- [ ] Documented project release (reviewed, tested, signed, multi-arch where validated)
- [ ] Security and reliability report summarizing completed audits and open risks
- [ ] Grant utilization report (transparent breakdown of expenses and outcomes)
- [ ] Community engagement session #2

---

## Proposed Six-Month Targets (Targets — Not Actual Results)

| Metric | 6-Month Target | Current Verified Value |
| --- | --- | --- |
| Cumulative installations | 100 | *Not yet tracked / unmeasured* |
| Monthly active users | 30 | *Not yet tracked / unmeasured* |
| External contributors | 10 | *See [CONTRIBUTORS.md](CONTRIBUTORS.md)* |
| Documented integration test scenarios | 20 | *Pending formal scenario docs* |
| Technical guides | 10 | *Docs site scaffolded in `docs-site/`* |
| Community sessions | 2 | 0 |
| Documented project release | 1 | 0 post-grant milestone releases |

## Longer-Term Technical Ideas (Unscheduled)

- Multi-architecture (`linux/arm64` + `linux/amd64`) panel container images and automated CI release builds
- Optional PostgreSQL driver build profile (leveraging existing portable migrations)
- Sigstore/cosign artifact signatures and SBOM publishing per release
- Formalized `openoxide` version alignment across workspace crates and `/api/v1/version`
- Zulip community server integration (once confirmed and active)

Have feedback on priorities? Open a topic in [GitHub Discussions](https://github.com/ananddub/openoxide/discussions) (once enabled) or submit a feature request issue.
