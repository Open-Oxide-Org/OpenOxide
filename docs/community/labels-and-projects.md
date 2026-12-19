# GitHub Labels & Projects Board Specification

> **Status:** Draft specification for manual GitHub configuration. No remote labels or Projects boards were created automatically.

## Label System

| Label | Color | Description |
| --- | --- | --- |
| `bug` | `#d73a4a` | Something is not working as expected |
| `enhancement` | `#a2eeef` | New feature or improvement |
| `documentation` | `#0075ca` | Improvements or additions to documentation |
| `security` | `#b60205` | Security hardening or vulnerability-related work |
| `performance` | `#fbca04` | Performance investigation, profiling, or benchmarking |
| `frontend` | `#1d76db` | Inertia, React, TypeScript, Tailwind, or UI |
| `backend` | `#5319e7` | Control panel Rust code, routes, models, or jobs |
| `agent` | `#0e8a16` | `openoxide-host`, `agent_grpc`, or `wasm_monitor` |
| `infrastructure` | `#c2e0c6` | Docker, Swarm, Traefik, installer, CI/CD, or releases |
| `testing` | `#bfdadc` | Unit, integration, or end-to-end tests |
| `good first issue` | `#7057ff` | Good starting point for new contributors |
| `help wanted` | `#008672` | Extra attention and contributions welcome |
| `community` | `#d4c5f9` | Discussions, onboarding, governance, or outreach |
| `breaking change` | `#e99695` | Changes existing behavior, config, API, or schema |
| `priority: critical` | `#b60205` | Blocking outage or severe security issue |
| `priority: high` | `#d93f0b` | Important bug, security fix, or milestone item |
| `priority: medium` | `#fbca04` | Standard planned work |
| `priority: low` | `#0e8a16` | Minor polish or nice-to-have improvement |

*(Additional Dependabot label `dependencies` (`#0366d6`) may be added for `.github/dependabot.yml`.)*

## GitHub Projects Board Columns

Create a repository-linked GitHub Project (Board view) with the following columns (Status options):

1. **Backlog** — Triaged issues not yet scheduled for the current milestone
2. **Planned** — Committed for the current month/milestone
3. **In progress** — Actively being worked on by a contributor or maintainer
4. **In review** — Open pull request awaiting review or requested changes
5. **Testing** — Merged to staging/branch or awaiting integration/manual verification
6. **Completed** — Verified, merged, and closed (or shipped in a release)

### Recommended Project Fields
- **Status:** Backlog, Planned, In progress, In review, Testing, Completed
- **Priority:** Critical, High, Medium, Low
- **Area:** Backend, Frontend, Agent, Infrastructure, Security, Docs, Testing
- **Milestone / Month:** Month 1 – Month 6 (aligned with `ROADMAP.md`)
- **Difficulty:** Beginner, Intermediate, Advanced
