# Three-Minute Demo Video Script

> **Guidelines:** Record against a real, local/disposable OpenOxide instance (`v0.1.20`+). Do **not** expose real IP addresses, credentials, tokens, emails, or production servers. Use a sample public repository (e.g., a minimal Node/Rust/static app).

## Timing Overview (3:00 total)

| Time | Segment | Screen |
| --- | --- | --- |
| 0:00 – 0:25 | Intro & Architecture | Banner / `README.md` / Architecture diagram |
| 0:25 – 0:55 | Panel & Server Connection | `Servers.tsx` & `Swarm.tsx` |
| 0:55 – 1:40 | Deploy a Sample App | `ProjectShow.tsx` → `ServiceShow.tsx` → `DeploymentShow.tsx` |
| 1:40 – 2:10 | Topology Canvas & Live Ops | Architecture canvas right-click → Logs & Terminal |
| 2:10 – 2:40 | Proxy, Backups & Workspaces | `Infra.tsx`, Backups tab, Workspace switcher |
| 2:40 – 3:00 | Roadmap & Wrap-Up | GitHub repo + `CONTRIBUTING.md` |

## Narration & Actions

### 0:00 – 0:25 — Intro & Architecture
- **Action:** Show the OpenOxide GitHub README and the architecture diagram.
- **Voiceover:** "This is OpenOxide — a lightweight, Rust-powered, open-source self-hosted deployment platform licensed under Apache 2.0. It runs the web panel, queue worker, scheduler, and Reverb WebSocket server as a single process, and manages Linux servers through a static Rust agent (`openoxide-host`) over mTLS gRPC with SSH fallback."

### 0:25 – 0:55 — Panel & Server Management
- **Action:** Open `/servers` (sanitized local test server). Highlight connection transport (`gRPC` or `SSH`), live CPU/memory/disk metrics, and switch briefly to `/swarm`.
- **Voiceover:** "Here in Servers, we can see our connected Linux host with live metrics streamed over the authenticated tunnel. For multi-node clusters, OpenOxide also includes a Docker Swarm overview with node status and snapshot caching."

### 0:55 – 1:40 — First Application Deployment
- **Action:** Open a demo project → trigger a deployment for a sample app (Dockerfile or static site) → watch live streaming build logs in `DeploymentShow.tsx`.
- **Voiceover:** "To deploy an application, we pick a source and builder — OpenOxide supports Dockerfile, Nixpacks, Railpack, Heroku, Paketo, and static sites, plus archive Drops and Git webhooks. Clicking Deploy queues the job, builds a typed deployment plan, and streams logs back live over Reverb."

### 1:40 – 2:10 — Topology Canvas, Logs & Terminal
- **Action:** Switch to the stack architecture topology canvas (`@xyflow/react`). Right-click a running service node to open **View Logs**, then open **Open Terminal** (run a harmless command like `uname -a` or `ls`).
- **Voiceover:** "On the topology canvas, you can inspect services, domains, volume backups, and schedules together — and right-click any node to jump straight into logs or an interactive PTY terminal."

### 2:10 – 2:40 — Traefik `/infra`, Backups & Workspaces
- **Action:** Open `/infra` showing a sanitized Traefik YAML file in CodeMirror. Briefly show the S3 Backups tab (no credentials visible) and open the Workspace switcher.
- **Voiceover:** "OpenOxide also lets you inspect and edit Traefik configuration under `/infra`, configure encrypted S3-compatible backups for services, and organize teams and resources with multi-workspace access control."

### 2:40 – 3:00 — Close & Call for Contributors
- **Action:** Return to the GitHub repository showing `ROADMAP.md` and `CONTRIBUTING.md`.
- **Voiceover:** "OpenOxide is early-stage (`0.x`) and actively seeking testers, documentation contributors, and Rust/React developers. Check out the repository, roadmap, and `good first issue` drafts on GitHub. Thanks for watching!"
